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
record delivery. Use the [module migration table](#public-contract-migration-by-module)
to find an owner, its dependencies and the next check.

## Contract-first delivery

**Start with the consumer.** Name one operation, identify the person or
service using it and record the current result, authority and recovery path.
Establish the baseline for that boundary before changing dependencies.
Complete one path through the real host before copying the pattern elsewhere.
Use the [Distribution queue](../modules/module-presets-plan.md#89-distribution-owner-port-migration)
for migration order and the [optional UI checks](../modules/module-presets-plan.md#810-optional-integrations-in-owner-editors)
for affected surfaces. Neither depends on a new remote service or package catalog.

**Current phase.** Cover all [native owners](#public-contract-migration-by-module)
and their actual consumers. Verify existing operations, including ones
discovered while tracing a module. Keep isolated contract tests, host
bindings and affected generator checks in this phase. After the
[contract criteria](../roadmaps/platform-delivery.md#1-public-contracts-for-every-module)
are met across the inventory, finish the [uniform public-contract conformance
pass](#uniform-public-contract-standard-and-convergence) before moving to
product builds and then installation and recovery. New features and remote
deployment can wait.

Apply the [API test plan](../roadmaps/platform-delivery.md#api-tests-during-contract-migration)
as each consumer moves. Record owner contract, mounted API and installed
host results separately in the same operation record. Test each published
transport against the same business outcome and its own response format.
For an internal port or event, exercise the real caller or handler directly.
Do not add an endpoint solely for testing.

### Uniform public-contract standard and convergence

**Target:** one architecture and one recognizable public-contract style
across RusTok. A developer moving between modules should find the same
boundary, vocabulary, layout, validation, provider selection and verification
conventions without learning an unrelated local framework. Consistent structure
and source appearance are a deliberate acceptance criterion, not optional
cosmetic cleanup. Domain-specific semantics and necessary consistency
requirements still differ.

This is the delivery of the existing
[contract-first decision](../../DECISIONS/2026-12-13-contract-first-fluid-architecture.md),
not a new universal dispatcher or deployment model. Use two explicit passes
in the existing [inventory](#public-contract-migration-by-module).

#### Pass 1 — Complete migration and normalize guarantees

Apply the following checklist to each real operator, UI, module, job and
event-driven consumer as its boundary is migrated. Review both incoming and
outgoing operations, including SQL/FK and asynchronous lifecycle effects that
are not obvious from the direct import graph.

| Dimension | Required standard |
| --- | --- |
| Ownership and dependency | One canonical owner and source of truth; consumers depend on the narrow published operation, not the owner runtime, internal service, entity or private storage. Publish portable contracts in the owner's nested `<owner>-ports` package when an actual consumer exists. Existing re-exports preserve identical Rust types and are tracked as compatibility paths, never duplicate definitions. Classify migration-only and composition-root dependencies explicitly. |
| Contract boundary | Use shared `PortContext`, `PortError`, and `PortCallPolicy` for admitted callable ports wherever applicable. Specify supported input, result, absence, authority, error kind/code/retryability, limits and consistency. Keep money/quantity representation and domain identity canonical. No ORM, storage drivers, owner runtime or embedded registration in portable contract packages; transport adapters must not change the contract. |
| Selected provider and trust | A host or Distribution binds the explicitly selected capability (or documented optional absence). Do not silently reconstruct the owner or bypass a failed provider. Derive tenant, actor, channel, locale and authorization from trusted context. The owner rechecks authority; the consumer correlates identity, scope, completeness, revisions and other relevant response invariants before using the result. Distinguish legitimate empty results from unavailable or malformed providers. Use shared portable validation where the owner and consumers must agree. |
| Failure and time | Bound calls, batches and retries; retain the caller's deadline and stable typed, safe errors. Exercise missing, wrong-scope, unauthorized, malformed and stalled providers. Required work fails closed; optional behavior degrades only as specified. No raw storage errors or sensitive provider payloads in public messages. A timeout is not proof of rollback. |
| Writes and recovery | Preserve owner invariants, native transaction participants, ordering, outbox, side effects and invalidation. Require operation identity and durable replay/idempotency for retriable mutations; reuse of an identity with a different payload must conflict. Enforce expected revision/CAS where stale writes could lose updates. A key-presence check alone is not replay protection. Commit the successful receipt with the mutation and Outbox; only after an awaited, known rollback may a retryable lease be released for immediate exact re-admission. Unknown commit/timeout outcomes retain their receipt fence. Retain co-located atomic participants via explicit native typed capabilities rather than pretending a remote transaction is supported. |
| Evidence | One operation record links owner, consumer, host selection, supported profile/version, contract test results and affected mounted API behavior. Include positive and negative cases, rollback/replay where applicable, and native fixture versus isolated PostgreSQL/remote evidence separately. Verify portable normal/build dependency graphs and affected scaffold generation. A green layout or an unused declaration alone does not close an operation. |

Use existing concrete references rather than inventing a new framework:
[Tax request/result validation](../../crates/modules/rustok-tax/ports/src/lib.rs)
for bounded calculations;
[Product catalog commands and receipt semantics](../../crates/modules/rustok-product/ports/README.md)
and [Digital Keys/Accounting](#first-command-through-the-selected-provider)
for recoverable writes; [Product/Inventory native transaction collaboration](../../crates/modules/rustok-product/ports/src/inventory_lifecycle.rs)
for shared atomicity; and [Pricing portable contracts](../../crates/modules/rustok-pricing/ports/README.md)
for transport-neutral declarations and selected projections. These are
reference patterns for their stated scopes, not declarations that every
operation in those modules already conforms.

For example, Pricing now has four native receipt-bound commands and optional
locked-state CAS, but its standalone service still imports Channel runtime;
revision/ABA tokens, unmounted list lifecycle and remote write safety remain
open. Compare the verified Pricing known-rollback release path with earlier
Brand/Bundle/Relation receipt implementations during convergence, without
changing existing deployed key identities. Cart has a passing layout while its storefront operation still has a
runtime-root declaration; Channel, Search and Newsletter retain
storage/runtime features in their ports packages. Resolve the real
inconsistency, not merely the dependency counter. An owner may have no
published package if there is no external operation. Native transaction
participation and published events do not require a network call.

#### Pass 2 — Final structure, naming and presentation convergence

After the migration and guarantee review cover the inventory, perform a
dedicated cross-module conformance pass on every in-scope owner, including
previously completed rows, owners without a published package, and the first
reference implementations. Start with the [mandatory second-round CodeGraph
inventory](#mandatory-second-round-codegraph-inventory), remediate the
discovered contract gaps, and finish the common structure and style review.
Do not assume the earliest or largest implementation is automatically the
best. Select the strongest verified pattern for each operation class and update the canonical
[structural standard](#22-structural-standard-for-module-migration), the
[module scaffold](../modules/module-authoring.md) and relevant existing
verifiers together. Subsequent additions must use the same pattern.

##### Mandatory second-round CodeGraph inventory

The [Product CodeGraph investigation](../../crates/modules/rustok-product/docs/implementation-plan.md#cross-owner-public-contract-inventory--2026-12-23-codegraph-audit)
is the practical reason for repeating the entire owner inventory. It found
missing Brand admission, UI-local owner construction, runtime-root contract
declarations, transactional reference dependencies and foreign lifecycle
effects even after several targeted migration rounds. Cargo edges and a
passing layout were insufficient to establish operation coverage. A large
remaining gap is plausible; measure discoveries instead of assuming a
percentage or treating an earlier review as exhaustive.

For each in-scope owner, including Core, optional and currently unselected
owners, execute this sequence on a recorded current revision:

1. Require CodeGraph availability. Check `codegraph status`, run
   `codegraph sync`, and resolve stale or incomplete indexes (including
   unresolved references from interrupted runs) before trusting caller and
   impact results. Record the revision and graph status; if a reliable graph
   cannot be obtained, mark the second-round review blocked rather than
   passing a row from an old graph or substituting an import-only review.
2. Explore **both directions** from the owner's public ports and implementations,
   service constructors, entry points and storage/transaction adapters. Use
   `codegraph explore`, `callers`, `callees`, `implementations`, `impact` and
   `affected` as appropriate. Follow actual call chains through host
   composition (including provider selection, optional absence and fallback),
   REST/GraphQL, Admin/Storefront, CLI, workers, jobs and event handlers.
   Look for runtime re-exports, unpublished operations, private service access,
   duplicate implementations, unselected local owners, and unverified
   provider responses. Check every supported owner feature/profile, not only
   the default build or direct normal dependencies.
3. Corroborate the graph with locked Cargo metadata, source search, manifests
   and feature flags, actual registered ports and composition data. Inspect
   raw SQL and ORM relations, migrations, foreign keys/cascades, triggers,
   locks and transaction participants, events/Outbox, replay and idempotency,
   projections, caches, Index and invalidation. These dependencies may not
   appear as direct call or import edges. Trace actual data and authority
   flow in the relevant source; graph absence is not proof of independence.
4. Update the existing module row, linked owner record and applicable
   Distribution queue entry. Record each newly found or previously migrated
   operation with direction, consumer/provider, concrete graph query and
   source path, selected profile, behavioral invariant, classification,
   migration status, test command/result and revision. Distinguish a missing
   contract, bypassed binding, hidden storage/lifecycle collaboration,
   legitimate owner-local/host/migration-only dependency, and an existing
   conformant operation. Do not add ports for nonexistent consumers.
5. Remediate confirmed in-scope violations using the first-pass standard.
   Preserve transactions and existing behavior; test a coherent set of
   affected owner, consumer, selected-host and failure/replay cases. Refresh
   CodeGraph after changes and recheck affected callers in both directions.
   Reopen earlier rows whenever a newly discovered edge crosses an already
   reviewed boundary. Repeat until all in-scope candidates are classified
   and required repairs verified; do not mark a discovered gap complete
   merely because it is documented.

Use the existing inventory and owner plans as the **single progress record**,
not a separate audit ledger. Track second-round coverage, missing contracts
and bypasses discovered/repaired, remaining classified findings and blocked
reviews separately from first-pass counts. Report measured discoveries
against the refreshed inventory; record newly discovered edges immediately.
Completion requires a second-round review of every in-scope owner with no
unclassified or unresolved required boundary findings. If the tool cannot
verify an edge, record the limit and independently inspect the affected
source rather than silently passing it. This is a targeted public-contract
conformance pass, not initiation of the separate platform-wide audit
protocols. The active exclusion of Automation/Workflow still applies.

##### Source shape and final acceptance

The final source shape must be predictable: a nested `ports/Cargo.toml` and
`ports/src/lib.rs` with a clear canonical export surface; consistent
`dto`, `ports` and `validation` source modules where present (a file or
submodule directory according to size), optional transport code distinguished
from contract declarations, and native implementation/composition outside
the portable package. Agree and enforce the same ordering of imports,
declarations, traits and re-exports, naming of role and operation, request,
result and snapshot DTOs, typed error/documentation conventions and test
organization. Use one formatting configuration and the same idioms across
the contracts. No empty boilerplate modules or unnecessary abstraction layers;
the simple contract should look like the simple version of the same standard,
not a different design. Bring existing signatures and physical source layout
into alignment even when they already work, preserving business behavior and
supported wire compatibility through reviewed cutovers.

Record the target, each row's pass/fail/not-applicable status, actual evidence,
remaining drift and revision in the existing module table/linked owner
records. Add conformance checks to the existing dependency/scaffold/source
verification tools where they can reliably enforce the agreed standard;
then validate a generated module against the final template. Re-enter a
previously green row when it no longer meets a changed common convention.
Completion requires both passes: no unexplained formal or behavioral
deviations, no unreviewed operation, and evidence for every claimed profile.
Explicitly justified domain-specific exceptions must be recorded and reviewed,
not introduced as a second local standard. Do not declare an independent
provider, gRPC deployment or cross-process atomicity verified merely because
the source shape is uniform.

Final behavioral acceptance is a separate gate from layout and static checks.
For every reviewed owner relationship, retain the actual selected-provider
positive and negative tests and exercise the affected business operation via
its mounted host API; include tenant and permission isolation, failure,
retry/replay and rollback where applicable. Record unsupported/untested
profiles explicitly. Repeat the [dynamic language lifecycle matrix](../../crates/modules/flex/docs/implementation-plan.md#mandatory-dynamic-language-and-locale-lifecycle-acceptance)
for all Flex donors and all other owners with localized domain data: install a
previously unconfigured valid Channel locale at runtime, author and read the
translation, switch default/fallback, disable/re-enable and verify existing
data, tenant scope and parity of supported mounted clients. Explicitly
resolve the [Channel language policy gap](../../crates/modules/rustok-channel/docs/implementation-plan.md#channel-language-policy-gap)
and verify independent Channel language sets, exact scoped authoring and
channel-independent explicit translation before marking locale behavior conformant.
Do not certify
multilingual behavior solely from existing locale fixtures, a static check
or a successful build.

The active migration excludes the separately managed Automation/Workflow
work; their rows remain deferred and visible, not silently certified. Apply
the same target standard when their separately managed scope is integrated.
No changes to those owners are required by the current pass.

### First command through the selected provider

Digital Keys → Accounting is the embedded reference. The
[consumer](../../crates/modules/rustok-digital-key/src/controllers/mod.rs)
maps receipt and issue operations to [AccountingDocumentPostingPort](../../crates/modules/rustok-accounting/ports/src/lib.rs).
[Distribution](../../crates/modules/rustok-distribution/src/lib.rs) preserves an
explicitly registered provider and installs the embedded default only if
both owners are selected and no provider is registered.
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

On 2026-12-19, CodeGraph and source review traced the Digital Keys HTTP
posting route through its selected factory, stock amounts and Accounting
transaction. The embedded regressions passed on SQLite (2 executed) and
the explicit PostgreSQL 18.7 run passed (1 executed, including parallel
receipt and issue requests). They cover a registered provider taking
precedence over the default, the two permission gates, tenant and approval
checks, replay, and a forced journal-write failure rolling back its receipt,
sequence, header and postings without changing stock. The Digital Keys
server feature resolves the Accounting ports package, not the owner runtime.

Use these command tests as a reference for other bindings. Keep the
[installed posting scenario](../modules/module-presets-plan.md#84-digital-keys-and-accounting-in-one-table)
for the lifecycle stage.

### Next open binding

Follow the [layout findings](#contract-package-layout-checks) with an
operation trace. Start with **Order → Flex** and compare Product → Flex.
Identify the transaction participant for attached fields, prove rollback
with the owner write and separate migration-only dependencies from runtime
calls. Preserve atomicity when moving any implementation binding to
composition. Pricing's service-only Channel dependency now uses the selected
narrow co-located reader. Check the Social Graph consumer of Events in its
actual feature profile, and the Commerce Tax/Region compatibility imports.

Then review Channel, Search, Newsletter and Workflow contract dependencies.
Check Automation's webhook lookup of Tenant alongside its Workflow binding.
Continue through all remaining owners, including those without a nested
package. Follow reads, writes, callbacks, jobs, events and projections.
Use the [Distribution queue](../modules/module-presets-plan.md#migration-queue)
for existing binding evidence. Reopen tested operations when a contract,
binding or profile changes.

### Channel language ownership cutover

The [accepted decision](../../DECISIONS/2027-01-01-channel-owned-language-policy.md) supersedes
Tenant-wide authoring and inherited/subset Channel publication. CodeGraph on
`25a7a9fbce` found Cart and Order importing
`SharedTenantLocalePolicyTransactionPort`, mounted Flex consumers using the
same Tenant-backed capability, and Channel composition consuming
`application_locale_policy_port` from Tenant. Moving only the trait to
rustok-api is not a complete ownership fix. The locked baseline still has
71 owners, 48 nested ports, 104 public owner edges and four DDL-only owner
roots; keep the table measured from actual Cargo metadata.

Native owner slice (2027-01-01): the existing `ChannelLocalePolicyPort`
now reads and replaces one explicit policy (ordered runtime locales, default,
acyclic in-set fallback map), without selecting a Tenant language provider.
The native command preserves reserved settings, exact scope, CAS, deadline
and resolution generation; new Channel creation persists a revision-zero
platform creation seed. Migration
`m20270101_000026_materialize_channel_language_policy` transfers effective
historical policies under one transaction and refuses invalid/empty state.
The only Tenant language data read by the new policy implementation is
historical migration input, not a serving path. Existing HTTP/WS selected
delivery negotiation and GraphQL projection consume the explicit policy;
Channel's Leptos editor and REST/SSR DTO no longer expose inheritance or
Tenant language choices. At this checkpoint, runtime still performed the
preliminary Tenant language lookup; the following host slice removes it.
Independent admin/authoring paths, Channel name fallback SQL, Cart/Order
and Flex remain open. No owner-edge count change yet.
Scoped verification: 112 Channel + 8 portable Rust tests, SQLite
materialization/rollback and bootstrap, locked server Commerce/Flex and
Channel admin SSR compile, PostgreSQL fixture compile only; strict Channel
source guard and locked FBA table passed.

Host selected-delivery slice (2027-01-01): HTTP parses language preferences
before Auth and Channel resolution without reading language policy. The final
middleware negotiates once from the exact selected Channel projection and
attaches that same proof to GraphQL; Tenant cache reads occur only for the
explicit independent authoring scope. Failed selected authority does not
redirect to authoring. WebSocket resolves Channel before choosing its lease:
Channel leases bind the complete selected owner policy, its local cache token
and the existing durable Channel-generation/credential fences, and re-read
that owner during existing authority checks. Independent authoring still uses
its separate existing Tenant lease. Native Channel locale-policy edits now
participate in the same local/distributed resolution invalidation as REST
edits. No package edge change until application authoring migration.
CodeGraph traces the same selected admission helper from HTTP and WS and the
Tenant cache only from the explicitly independent finalizer branch. Scoped
server Rust evidence: 26 distinct locale/cache, selected HTTP/WS lease and
GraphQL projection regressions passed, including real mounted SQLite HTTP
with withdrawn Tenant language authority, two Channel policies, exact proof
reuse, owner drift and independent invalidation. Locked server `mod-commerce,mod-flex` library and channel cache
architecture fixture compiled. Source guards for Channel
FBA, runtime ordering, native cache invalidation and locked table passed
(six cache source tests; the separate pre-existing workflow trigger assertion
does not match the current scheduled/manual-only workflow and is not treated
as a runtime regression).

Independent attached/name inventory slice (2027-01-01): CodeGraph identified
the three mounted calls to the Tenant-backed attached locale helper and the
sole remaining production call to the base namespace default-locale SQL
helper. The mounted Flex attached adapter, registered donor admission and
embedded Product admission now validate the explicit canonical runtime locale
using the existing portable Flex validator, without a Tenant policy provider.
The parent/Modules, owner authorization, exact entity, schema generation and
original mutation transaction remain unchanged. Generic writes bind
the exact authored locale; generic snapshots and GraphQL independent display
use the neutral platform presentation fallback, and all-locales deletion no longer reads a
Tenant language fact. Channel names and resolution policy names use the
supplied host authoring/presentation locale or the explicit neutral detached
provisioning/display seed. Removed the uncalled namespace locale SQL helper;
the FK parent pin remains. This does not change Channel publication admission
or remove Tenant namespace isolation. Standalone Flex's eight operations,
host independent authoring, and Cart/Order remain open.
The scaffold donor fixture now tests exact independent authoring without a
language list and withdrawal of the entire donor's admission. Grouped scoped
Rust evidence: 114 Flex + 8 Flex ports + 112 Channel + 20 Channel SQLite
lifecycle + 8 Channel ports = 262 passed, one ignored. Source/FBA guards,
strict Channel and Flex lint, locked metadata table (71/48/104/4), and docs
passed. No Cargo owner edge was removed in this host/name slice.
Mounted server `mod-flex,mod-product` regression runner: eight attached/
registered donor tests passed, including independent localized User write in
`sr-Latn-RS`, rejection of `und`, exact locale isolation and response failure
rollback. Product static policy fixture lacked current deployment
co-requisites; the corrected full static policy membership passed the
focused Product regression, including canonical independent authoring, invalid
locale refusal and both live module decision fences. Total distinct verified
Rust cases for this slice: 271 passed (one ignored). Locked server library with `mod-commerce,mod-flex,mod-product,mod-taxonomy,mod-forum,mod-accounting` and four affected PostgreSQL test targets compiled successfully; live PostgreSQL was not executed.

Channel transaction participant slice (2027-01-01): the portable
`ChannelLocalePolicyTransactionPort<T>` now separates `read_in` (same-snapshot
display projection, including inactive retained Channels) from
`read_for_authoring_in` (fresh write admission). The native owner uses the
caller transaction, an active physical namespace fence and then an exact
shared Channel row lock (PostgreSQL); SQLite reserves its writer without
updating a row before reading. Invalid/missing/foreign/inactive policies and
invalid scope/slug fail closed. `authoring_locale_for` validates the exact
requested runtime locale and returns the selected default only when request
locale is absent. It grants no independent owner permission. The new base
namespace helper in rustok-api carries no language or tenancy routing
authority. The server composes the embedded binding separately from HTTP/WS
delivery; explicit optional withdrawal takes precedence over bare bindings.
No Cart/Order package or runtime consumer edge has changed yet.

Owner verification: 172 rustok-api, 113 Channel native, 20 Channel SQLite
lifecycle, eight Channel ports and one PostgreSQL fixture-supervisor tests
passed (314 distinct cases, five ignored live PostgreSQL cases). The new
SQLite authoring case reads uncommitted policy in the borrowed transaction,
verifies canonical selected language, refuses foreign/disabled scope and
proves rollback. The PostgreSQL fixture compiles and asserts shared admission,
conflicting owner/parent NOWAIT refusal and independent-channel access; its
database-dependent test has not been executed. A stale marketplace API test
fixture omitted the required owner-binding revision and was corrected without
changing production serialization. The minimal server profile executed the
new host binding regression (selected Arc identity, explicit withdrawal,
no Channel owner); the strengthened exact context-slug regression also
passed on the Channel owner runner. Total 315 distinct Rust tests passed;
five live PostgreSQL tests remained ignored. Strict Channel FBA and
lifecycle guards, the locked table (71/48/104/4), and docs passed.
Next Cart/Order trace: CodeGraph locates five fresh Cart authoring operations
(create, context change, normal/marketplace line insertion and checkout
preparation) plus response-default reads behind `selected_policy_on`.
Existing-cart operations currently acquire the Tenant authority before the
Cart row lock; the replacement must use an exact observed Channel identity
and recheck the identity on the locked Cart, avoiding Channel-after-Cart
lock inversion. Preserve the platform namespace admission separately.
Order has one fresh authoring call and a default projection call behind
`locale_policy_on`; distinguish independent explicit authoring, selected
Channel creation, and the receipt-bound checkout snapshot. A changed language
policy must not block exact replay or reinterpret an already admitted
checkout's saved locale/title. Do not project a new default into historical
data. Verify these cases before removing either package edge.
The Cart pricing scope and optimistic pricing observation include
`locale_code` (including absence), and Commerce currently treats absence
as platform fallback in Product/Inventory and Order preparation. Do not
silently fill that field after pricing admission: channel-scoped creation
must materialize the effective admitted language before any pricing
observation; subsequent context updates and checkout must use the same
effective target in the portable context projection, pricing plan, locked
Cart row, immutable checkout snapshot and Order creation. For an attached
old record with no effective locale, require exact admitted context and a
matching price plan before fresh effects rather than guessing a language.
Detached independent operations accept the explicit canonical runtime tag
or the operation's neutral presentation seed. Separate delivery policy from
historical display and replay, and separately retain active namespace
admission. The existing owner port makes all of these operations enforceable
without constructing native Channel or any Tenant language authority.
CodeGraph also ties `CartResponse::project_context` to REST shipping/context,
GraphQL context updates and the selected pricing planner, while
`CartPricingScope::with_input` participates in the locked owner preserve/reprice
checks. The existing tri-state patch intentionally distinguishes omission
from explicit null; do not collapse both to a stored locale. A reset for a
Channel must resolve the selected Channel default before pricing, carry the
exact normalized target (and relevant owner selection evidence) to the
transaction, and revalidate it against the current owner under the fence.
For direct create with no prior prices the owner can select and persist
the admitted default itself. Preserve both transports' tri-state semantics
and explicit pricing mismatch refusal. Order has separate
`create_pending_checkout_order` and `complete_checkout` owner-port paths;
both must use the saved prepared identity and locale without requesting a
new language grant during replay.

Cart native cutover (2027-01-01): the Cart normal/build Cargo dependency now
uses Channel ports instead of Tenant ports; the native Channel runtime is a
test-only dev dependency. The table changes the Cart owner pair from Tenant
to Channel, leaving total counts unchanged. The real selected host slot
feeds Cart's shipping/Region/Tax runtime and all bound owner mutations.
Fresh Channel creation materializes the admitted effective language in
`locale_code` before price observation while preserving an explicitly
ID-only Channel selector (no manufactured slug). Existing-cart mutations reserve
the physical namespace, observe the exact Channel, obtain its authoring
proof and verify the identity again under the Cart lock. Channel-scoped
context changes require an explicit effective priced target; independent
authoring uses canonical runtime locale or the neutral seed. An inactive
or withdrawn policy cannot grant new effects. Historical checkout and
abandonment read the saved locale/title without reauthorizing publication.
The portable atomic checkout pricing plan now includes the exact effective
locale alongside region/currency/Channel; a substituted quote is refused
and the CAS transaction rolled back. Commerce pricing no longer borrows a
page locale for a Channel Cart without a saved effective target. The prepared
checkout plan uses the immutable Cart language instead of the Tenant
language service; Regional currency checks remain selected. The broader
Commerce storefront context / tri-state reset pre-pricing language selection
and Order owner admission remain pending, not a second Cart authoring path.
Verification: 118 Cart / Cart ports (32 native unit, 2 checkout concurrency,
1 lifecycle serialization, 70 Cart service, 2 module, 11 portable) and
403 Commerce (401 library + 2 module) = **521 distinct Rust tests passed**.
The real SQLite native Channel fixture proves default materialization,
canonical script/region titles, substituted locale pricing rollback, denial
after policy withdrawal/change and frozen checkout/abandonment display.
The actual Commerce prepared-context regression proves saved
`sr-Latn-RS` without a language provider. The existing ID-only native
shipping test proves that no page slug is injected. Selected server
`mod-commerce,mod-flex`, Cart storefront SSR, Commerce and migrations
libraries compiled with the affected 12 integration targets; no live
PostgreSQL execution or deployment acceptance claimed. Fifty distinct
mutation source tests, strict Cart FBA layout and locked metadata table
passed. Locked Cart normal/build tree contains Channel ports and neither
Tenant ports nor Tenant/Channel runtime. Counts verified **71/48/104/4**.


Order native cutover (2027-01-01): direct fresh scoped creation obtains the
exact selected Channel transaction proof under the active physical namespace
fence before schema/owner writes; detached creation is independent. The
public checkout creation and completion ports use the same immutable
prepared language resolution (Cart context wins) rather than obtaining a new
publication grant. New Order snapshots materialize the effective locale;
ordinary context-free reads and lifecycle transitions use the stored language
without a provider, while explicit contextual reads remain explicit. The
owner's public pending-creation response check rejects substituted language
evidence. Host selects the existing Channel transaction port and no longer
selects Tenant language for Order. The real SQLite Channel fixture proves
script/region default materialization, exact selector rejection, policy
withdrawal, disabled-language refusal, continued historical lifecycle reads,
independent translation creation and an inactive namespace fence. Both
public checkout entry points were tested with no live language provider;
missing and substituted snapshot locale cannot create an Order or pass the
pending receipt validator. Core packet: 484 distinct Rust tests passed
(403 Commerce, 81 Order/native/portable); additional integration packet:
80 inventory, nine cancellation, 43 order/inventory lifecycle, eight returns,
one Commerce Payment retry and nine Payment owner tests = **634 distinct
Rust successes**, six ignored across both packets. Updated fixtures seed the
actual active physical namespace, not a language whitelist. 36 source mutation
tests, strict Order FBA layout,
locked contract table and docs checks passed. Selected production
Commerce/Flex server, Cart SSR, Payment/Order/Commerce/migrations
and 18 affected integration targets compiled. Locked Order normal/build
contains Channel ports only, no Tenant or native Channel. Table remains
**71/48/104/4**; live PostgreSQL/deployed acceptance not claimed.

Commerce storefront cutover (2027-01-01): StoreContextService now consumes
the selected public Channel locale read port. Fresh creation uses the
admitted request Channel; existing-cart REST/GraphQL/native pricing, context,
shipping and fresh Payment use the exact saved Channel identity and effective
locale, not the page or Tenant. Explicit null reset resolves the selected
default before prices and passes its revision to the Cart owner; omitted
locale preserves saved language. The Cart transaction refuses a changed
revision/default before any effects and still checks exact pricing scope.
Detached context accepts canonical explicit locale or neutral seed without
language authority. Historical checkout and reusable Payment retain original
evidence. Host runtime no longer publishes the old Tenant storefront binding.
Verified **582 distinct Rust successes** (115 Cart/native/portable, 466 Commerce
including 57 transport failure-contract cases, two ignored, plus one real migrated SQLite context smoke), 30 source
mutation tests, actual REST/GraphQL reset and stored language tests, native
default-revision race refusal, exact Channel identity and provider withdrawal.
Selected Commerce/Flex server, Cart SSR and 13 affected integration
targets compiled. No live PostgreSQL or deployed acceptance claimed.
The table remains **71/48/104/4**, since Commerce already uses Channel ports.
Standalone Flex cutover (2027-01-01): all eight locale-dependent standalone
operations accept the typed canonical operation locale instead of a
Tenant transaction policy. REST and GraphQL select explicit operation
language or the admitted presentation context through one parser; invalid
language fails before localized writes. The native serving adapter
retains its original physical namespace and Modules fence, and detached
writes pin the same active namespace. Exact translation rows, fallback
display, schema/entry serialization, durable journal/Outbox and all-locales
deletion stay with the owner. No Tenant or Channel publication authorization
is acquired for independent data. The last consumer of the Tenant native
language transaction was removed, together with that public trait, native
adapter, authoring whitelist helper and the unused former storefront
language adapter/type. Remaining Tenant read/CAS and platform policy are
not removed yet. **193 distinct Rust successes**: 172 Flex/Tenant/portable
cases, 19 actual server standalone tests (including explicit REST and
GraphQL locale against the same governed owner), one isolated SQLite
namespace/translation regression and one exact locale/error unit regression.
Two initial old fixtures expecting a Tenant default and one unbound test
event writer were corrected without weakening owner admission. The selected
server profile compiled native and PostgreSQL fixture targets; ignored
PostgreSQL cases were not executed. Strict Flex and Tenant FBA, standalone
and multilingual source guards, locked table and documentation passed.
Counts **71/48/104/4** unchanged; the deleted language adapter was host
composition, not a separate application owner pair. Next boundaries:
Pages/Translation and independent host language use.
Pages homepage cutover (2027-01-01): assignment and Web workspaces and
page-options consume the exact selected Channel locale projection instead
of the Tenant-backed general language reader. Verify tenant, channel ID,
active revisioned configuration and exact slug where publication is read.
Fresh commands carry ordered enabled-language directory and revision
under the native Channel profile CAS lock. A stale or substituted directory
cannot authorize a write; direct native writes also reject languages not
enabled on the locked Channel. Web routing uses only that locked directory
for collision checks. Operator read workspaces refuse stale locale cohorts.
Exact completed receipt observation/replay still precedes current policy
admission, preserving historical result after language deactivation.
Starter preserves all blueprint translations, but assigns only exact
languages enabled in the selected default Channel. Retry preserves
operator-cleared slots and never changes Channel language policy.
Verified 284 scoped Rust cases (113 Channel, eight Channel ports,
157 Pages, three module tests and three real Starter SQLite integrations), strict Channel FBA, source guards and
locked graph table (71/48/104/4), and documentation governance. The
selected embedded storefront server and Starter plus both affected
integration targets compile. Real Starter SQLite verifies the default
English-only Channel retains the Russian working/published translation
without adding a Russian homepage slot or changing the language policy.
Pages mounted public delivery cutover (2027-01-01): REST metadata and
artifact, GraphQL public by-id/by-slug/list and landing, and Leptos route,
detail/list, home/category/section reads use the host's exact
ChannelLocaleProjection. The request-bound selection validates tenant,
Channel ID/slug, active state and revisioned language configuration.
Configured fallback stays inside the enabled set; no automatic base-tag
or platform locale extends a scoped publication. Independent reads use
presentation input and neutral seed without Tenant default. Public list
membership is filtered in SQL before count/pagination; response language
inventory excludes disabled locales. A hidden candidate may proceed to
another admitted route candidate, but a missing/unpublished target still
fails closed. Artifact bindings and immutable cache access use only the
admitted candidates; translations remain intact for independent authoring.
207 scoped Rust tests passed, including GraphQL, REST, seven native
storefront/owner SQLite integration targets and selected embedded server
with actual content-demo and relay route test targets compiled. Focused
source guards, locked FBA table **71/48/104/4**, and docs verified.
SEO public target route context (2027-01-01): the host composes the
verified Channel identity, revision, enabled set and fallback map into
portable `SiteLocaleAdmission`. REST, GraphQL and Leptos pass that
request-local context to the SEO routing service; the slug-only method is
removed. SEO checks the exact scope before provider reads and validates
the returned effective fallback locale and alternates; scoped explicit
metadata cannot rebind the canonical locale. Pages uses the same exact
candidate grammar, filtered metadata inventory and exact landing bindings.
The portable SEO target context does not introduce a Tenant/Channel edge.
CodeGraph identifies both live and background sitemap collectors; persisted
jobs/files currently use tenant/path and need an exact Channel identity and
revision cut before scoped XML can be claimed safe. Blog/Forum/Product/
Taxonomy provider-specific fallback, sitemap jobs/files, Translation and
independent host locale remain open. The grouped local library packet passed
510 tests (173 API, 159 Pages, 168 SEO and 10 SEO target contracts); exact
proof withdrawal/substitution, policy-only candidate selection and authoring
inventory were exercised. The selected `embed-storefront,mod-seo,mod-pages,mod-forum,mod-blog`
server library compiled locked/offline. Focused source guards, documentation
governance and the locked graph table **71/48/104/4** passed. No live PostgreSQL/deployed acceptance claimed.
Blog, Product and Taxonomy provider slice (2027-01-01): shared SEO route
admission distinguishes independent, selected and unavailable context.
The neutral API selects the first exact available translation in the
Channel's configured chain. Blog's canonical post response mapper filters
public language inventory and checks the selected active Channel ID/slug
before/after its read. Product single/batch projections share the same
selected effective locale and cover alt selection; one handle executor
orders exact candidates and prohibits unrelated locale lookup for scoped
requests. Taxonomy uses the existing owner category materializer with exact
selection and filtered alternates; route key ambiguity and Product-owned
SEO copy identity remain intact. Pages uses the shared route selector.
CodeGraph shows Forum has two discovery/metadata layers plus separate
canonical topic and Category route services; that affected boundary must
move together, rather than filtering only the end record. Forum,
sitemap generation/file scope, independent host locale and Translation
remain open. No additional owner dependency is introduced.
Grouped locked/offline verification: 976 distinct Rust tests passed
(173 API, 244 Blog, 159 Pages, 337 Product, 10 SEO target contracts,
53 Taxonomy), four ignored. The stale Blog retired-route fixture now uses
two real project-owned posts instead of a nonexistent shared target ID;
the formerly failing case passed on a focused rerun without weakening
the route-target tenant guard. Exact fallback/disabled alternate and
withdrawal cases include actual Blog/Product/Taxonomy SQLite reads,
Product single/batch parity and same-handle resolution. Selected server
library with `mod-seo,mod-blog,mod-product,mod-pages` compiled locked/offline.
Focused source guards and locked FBA table **71/48/104/4** pass. The historical broad
`verify-product-category-seo-seam.mjs` still expects retired donor
writes and old sequencing; the same five failures were reproduced from
unchanged HEAD, independently of this public-read cut.


Forum transparent storage continuation (2027-01-01): the prior Topic/Reply
storage cut left compile-time UUID callers in Forum integration tests.
The full Forum test-target check now passes with the existing admitted
`StorageScope`. Category exact/list/tree audience reads, inherited category
visibility and normalized policy loader, SEO public discovery and Search
projection dispatch use the same typed binding; selected Taxonomy and
audience-facts ports still receive the exact wire identity at the adapter.
No owner package or edge has changed. The current Forum SEO language policy,
richer Topic audience internals and remaining write-side policy/worker paths
are not yet complete; keep physical partition constraints independent of
the Channel language cutover.
Runtime verification: 397 distinct scoped Rust tests passed after correcting
the stale partition/provider/authorization fixtures and the owner-only
repeated-delete preflight. All Forum test targets and native Admin/Storefront
SSR libraries compiled, and the locked/offline server `mod-forum,mod-seo`
profile compiled after fixing its mis-typed Flex topic locale argument;
focused Taxonomy, anonymous discovery, public SEO
discovery and deletion source guards passed. No live PostgreSQL acceptance
claimed. The broad architecture guard identifies three separate findings
(Blog's neutral proof field, Order's test fixture and rustok-test-utils'
Channel ports edge). Three historical Forum source scripts reference files
already absent from the pre-cut HEAD; do not treat them as runtime evidence.


Forum Topic audience continuation (2027-01-02): CodeGraph traced the
internal audience read/visibility, notification/reaction, Search projection,
author edit and structural consumers. The same admitted scope now binds
policy get/set, inherited/local selectors, pre/post-hydration admission,
transaction-owned author checks and merge reconciliation. The normal policy
service and reconciliation share the bounded normalized reader and one
local-layer writer; the source timestamp and original lock hash/order are
preserved. Explicit foreign storage admission fails before the selected
provider. No new owner dependency; locked FBA inventory remains 71/48/104/4.
All Forum test targets compiled; 401 distinct Rust cases (350 library)
passed after targeted fixture repairs, plus 32 structural source mutation
checks. The exact 21G historical receipt/event fixture no longer runs the
current full merge against its pre-migration schema. The selected server
`mod-forum,mod-seo` library and two PostgreSQL fixture targets compiled;
no live PostgreSQL execution claimed. Remaining create/moderation policies
and Channel language work are still open.

Forum creation-policy continuation (2027-01-02): CodeGraph traced category
Topic-create/Reply-create and Topic-local Reply-create policy services,
authorizers, split/fork and reply-range move. The existing admitted
`StorageScope` now flows through managed policies and preview/transactional
authorizations, including the shared exact transport-context verifier.
One existing ancestry materializer, normalized selector writer, command facts
resolver and ordered Reply-create lock owner replace repeated implementations.
The selected hierarchy is reached only after Forum membership proof; the
borrowed Topic row must match the request binding. Existing physical keys,
lock hashes, layer conjunction and fail-closed facts semantics are preserved.
All Forum test targets compiled; 388 distinct Rust cases (351 library,
37 integration; focused reruns corrected the missing selected native
Taxonomy fixtures) and 62 structural/create source mutation cases passed.
The selected server `mod-forum,mod-seo` library compiled. No live
PostgreSQL execution or owner-edge count change. Moderation and Channel-language
policy remain separate open work.

Forum moderation-policy continuation (2027-01-02): CodeGraph traced
the managed category moderation policy, exact Topic/Reply authorization,
and native moderation writer admission. These paths carry the admitted
storage scope and reuse the shared bounded hierarchy, selector write and
command facts resolver. A foreign target is rejected before selected owner
reads. Existing category and solution locks, layer conjunction, explicit
author-owned solution permission, and transactional publication effects
remain intact. No dependency or schema changes. 420 successful Rust case
results (414 executed, six PostgreSQL fixtures not executed without a database)
and 84 source mutation checks, exact selected Taxonomy guards, and the locked
FBA table 71/48/104/4 passed. The expanded owner fixtures now explicitly bind
the selected Events publisher and transaction-aware settings providers;
locked-topic authorization tests distinguish ordinary authors and moderators.
All Forum test targets and the selected locked/offline server
`mod-forum,mod-seo` library compiled separately.

Forum moderation-entry continuation (2027-01-02): CodeGraph traced
`ModerationService`, `ForumModerationReportService` and the shared subject
revision reader across all exposed callers. The already-admitted scope reaches
command and reporting owners from GraphQL, HTTP, native SSR and Starter.
Author solution commands validate any supplied context before effects.
Reports validate exact reporter identity and storage before lookup, read
the same owner revision within the locked read transaction, and submit
only after that transaction commits. Native report composition now forwards
the selected Taxonomy capability, matching GraphQL. No dependency or schema
change. All Forum test targets compiled; 424 executed Rust cases, six
PostgreSQL fixture cases without live execution, 584 source mutation cases
and 263 selected Taxonomy edges passed. Native storefront SSR, Starter Forum,
and the selected server profile with both affected PostgreSQL test targets
compiled. The locked table remains 71/48/104/4.
The trusted application/effect adapter remains its own follow-up.

Forum trusted moderation continuation (2027-01-02): CodeGraph traced the
native subject adapter, shared effect owners and parent/revision lock chain.
The trusted port binds one storage scope for receipt admission and all
owner operations. The deployed receipt key/namespace, exact review checks,
parent and solution locking, canonical publication/removal and SQL
partition identity stay unchanged. The platform writer provides SQLite
IMMEDIATE and PostgreSQL READ COMMITTED, eliminating the separate SQLite
no-op UPDATE. Completion errors explicitly roll back effects with the
receipt transaction. Exact replay validates the decoded decision, subject
and applied revision without live re-admission. No dependency/schema change.
379 executed Rust cases (six PostgreSQL fixtures without live execution),
including focused re-verification of the final port admission and receipt
rollback, and 60 source mutation cases passed. All Forum test targets,
the selected distribution lost-response test and server Forum+Moderation+SEO
compiled on the refreshed checkout. Locked FBA 71/48/104/4.

Forum managed category audience continuation (2027-01-02): CodeGraph
traced the defining policy service, replacement facade and all policy
consumers. One owner now handles managed read/write on the admitted
`StorageScope`, with the common ancestry materializer, normalized selector
writer and platform writer transaction. The redundant facade and individual
selector wrappers are removed. Exact category membership precedes Taxonomy,
and readback/projection invalidation remains in the same transaction.
No schema or dependency change. All Forum test targets compile; 403 distinct
Rust cases passed after focused fixes to selected Taxonomy and bounded facts
fixtures and non-oracular archived-target expectations. 590 source mutation
cases and 262 bounded Taxonomy composition edges verified. The selected server
and private-trusted-exclusion PostgreSQL test target compiled; live PG not run.
Locked FBA 71/48/104/4.

Forum import/export continuation (2027-01-02): native inventory, planning,
read/mapping and import resolution/preparation retain one admitted
`StorageScope`. The external export fragment preserves its wire field.
The import command checks the prepared storage identity against its actual
admission, removes the old parallel executor and uses a single
tombstone-aware owner transaction with the selected Taxonomy capability,
shared writer and Flex/projection fences. Exact historical deleted replies
remain in owner export. Real SQLite execution exposed the historic
Deleted/null constraint violation; one private non-public provisional reply
now transitions atomically to Deleted with the exact admitted timestamp
and existing delete revision. No new owner edge/schema. 414 executed Rust
cases (six PostgreSQL fixtures not run), fourteen import/export source
guards and the Flex multilingual guard passed. The selected server library
mod-forum,mod-seo compiled. Locked FBA 71/48/104/4.

Forum Search continuation (2027-01-02): the native projection/eligibility
and category scope pipeline now carries one admitted `StorageScope` from
the existing Search wire adapter through bounded SQL, exact route, selected
Profiles and Taxonomy calls. The base visibility-only category executor and
uncalled tag helpers are removed; selected category scope now always consumes
the full inherited audience tree. Rebuild and entity refresh share exact
category identity/locale validation, deterministic cursors, and public-only
author proof. The existing scope replacement/invalidation revision and wire
contracts remain unchanged. Verified 394 Forum Rust cases (including the
real SQLite scope/cursor fixture), four Search consumer source tests, nine
source guards (260 selected Taxonomy edges), documentation governance and
the selected mod-forum,mod-seo server library plus five PostgreSQL/Iggy
fixture targets compile. No live PostgreSQL or Iggy execution is claimed.
FBA Cargo table remains 71/48/104/4. Forum
projection inventory is independent of Channel publication; remaining work
includes worker reconciliation and explicit selected Channel-language SEO.

Forum reconciliation continuation (2027-01-02): counter, mention,
attachment holds, solution and subscription reports retain the admitted
`StorageScope` through the bounded page and physical SQL adapter. One
`ReconciliationExecutor` supplies the operator fence, existing metrics/page
bounds, read-only PostgreSQL repeatable-read or SQLite snapshot and awaited
settlement. GraphQL reports share one active-storage/actor admission; Media
and Notifications contexts no longer take a Tenant default language.
Selected Media validates the exact operator, scope, bounded ordered page and
cursor before local reads, then uses a single deadline with the reverse
lookup limited to the admitted Forum page (not its lookahead row).
Independent exhausted cursors are preserved; no owner hold is mutated.
Historical merge-route backfill binds the same storage from receipt scan to
canonical alias writer and uses the platform write transaction/rollback.
No new schema, package or runtime edge. Verified 379 distinct Forum Rust
cases including selected Media SQLite pagination, foreign scope/actor and
deadline, reconciliation GraphQL, drift fixtures and historical alias replay;
six source guards, eight executor mutation tests and selected mod-forum,mod-seo
server compilation passed. Live PostgreSQL/remote Media evidence and
automated repair remain open. Locked FBA table remains 71/48/104/4.

Forum deferred recipient and Reactions continuation (2027-01-02): the
selected recipient-context resolver and host identity/RBAC lookup retain
one admitted `StorageScope`; the portable request keeps the physical wire
UUID. The bounded lookup checks the exact actor, storage, locale, channel,
correlation and request metadata, rejects substituted scope/channel or
extended deadline, validates bounded claims/roles, and forwards only the
remaining budget. Identity and grants stay host-owned. The Reactions subject
provider uses bound live topic/reply queries (no string-interpolated UUID),
exact current audience admission with local revalidation, resource Read
permission and bound canonical current-content-revision queries. GraphQL,
native SSR and attachment consumers use the same revision owner.
No new package/schema/event edge. After the local machine reconnected, the
locked/offline single-job run passed 372 distinct Forum Rust cases (362
library and ten selected reaction, quote-revision and notification SQLite/
contract cases). Forum, native SSR and the selected server mod-forum,mod-seo
profile compiled; eleven source guards verified the selected owner and
transport boundaries; FBA 71/48/104/4.
Forum notification recipient withdrawal cutover (2027-01-02): one selected
recipient-context authority, no anonymous substitute for public topics, replies
or mentions. Missing capability returns retryable unavailable before successful
description, audience completion, candidate admission or target open. One
live/open topic metadata loader replaces duplicate public/description/audience
loaders; bounded identity descriptors are not delivery grants. Existing
recipient Read, audience, subscription and current mention revision checks
remain intact. CodeGraph links materialization and candidate admission to
Notifications' existing retryable worker error path. All 369 distinct scoped
Forum Rust cases passed (362 library, seven SQLite scenarios); seven source
guards, seven mention-integration mutation tests and locked FBA table passed.
Selected mod-forum,mod-seo server profile compiled. Live cross-owner delivery
evidence remains open.

Forum selected Channel publication SEO (2027-01-02): registered Category and
Topic target/route reads use the request-bound shared exact publication
contract; selected configured candidates bind the admitted saved translation,
disabled canonical URI locales and hreflang are excluded, and one owner
snapshot feeds metadata instead of the duplicate public read. Independent
authoring and neutral Search/bulk/sitemap inventory are unchanged. The
registered-provider SQLite test proves two selected Channel language
projections over the same real translated Forum storage, denial without or
with foreign selection, disable/restore with unchanged neighbor, and unchanged
audience/authoring. 366 scoped Rust cases, three source guards and locked
FBA counts passed; selected mod-forum,mod-seo server profile compiled. The
Forum strict lint still identifies the catalogued missing portable ports package.
Not a live Channel CAS/cache or deployed acceptance test.
Persisted scoped sitemap and remaining Forum storefront locale admission
remain open.

Forum exact storefront route/Topic publication (2027-01-02): shared
ForumPublicationLocale checks the storage and selected Channel ID/slug
against the host language proof before GraphQL/native route/tombstone
resolution. Canonical owner identity remains fixed; configured translation
candidates, exact canonical descriptor and the final audience-qualified
locale are rechecked. Disabled or foreign URI languages return absence and
cannot manufacture Gone. Exact GraphQL selected Topic/current/quote revision
and native topic-current-revision use the same selected policy on the
audience owner, with exact rehydration and current canonical/audience
validation. Independent authoring and raw durable translations remain.
378 scoped Rust cases passed, including exact configured Category redirect,
localized Topic body/revision disable/restore and foreign proof tests. Native
SSR and selected server profile compile; five transport source guards
passed. The mixed native data/widget, category/topic/reply lists and REST
delivery, native/GraphQL selected Reply revisions, persisted scoped sitemap
and portable Forum ports remain open.

Forum selected Topic list publication (2027-01-02): one owner keyset scan
filters exact saved configured translations before pagination, search and
lookahead; selected content and localized metadata bind the same locale,
available locales exclude disabled languages. Cursor scope now includes
selected Channel ID, policy revision and candidate inventory. Public and
authenticated/unread GraphQL and native widget Topic reads share the
selection. Distribution uses the existing connection-bound Taxonomy-owned
Tag vocabulary snapshot and portable exact candidate selector, without
unrelated fallback or a new package. 372 scoped Rust cases passed (including
real SQLite page size one, disable/restore, stale cursor and exact label
exclusion, and portable Taxonomy selection); six source guards, twelve
Product receipt mutation checks and native SSR/selected server compilation
passed; locked FBA unchanged. Category
tree and Reply locale, other REST surfaces, scoped sitemap and Forum ports
remain separate.

Forum selected Category publication (2027-01-02): existing strict Taxonomy
owner materializer validates exact requested identities and full hierarchy
before selected configured copy is returned. Selected Category tree, flat list
and detail exclude branches with an untranslated ancestor, preserve accurate
counts and hierarchy depth, and scan through an empty language-filtered raw
batch. Native/GraphQL require the same bound Channel policy; foreign
authenticated request context retains typed validation before provider work.
SEO Category/Topic use the same selected public discovery read, removing
duplicate locale rehydration paths. 397 Rust cases passed (real SQLite tree/
ancestor selection, strict integrity, audience, wiring), nine source guards
and 524 mutation checks; native SSR/selected server and PostgreSQL integrity
fixture compiled (no live PostgreSQL). Locked FBA remains 71/48/104/4. Reply locale,
remaining REST, persisted scoped sitemap, canonical Forum ports and live
evidence remain open.


Forum selected Reply publication (2027-01-02): selected exact bodies and
localized relation revisions/saved quotes share one owner snapshot. The
storage-bound candidate SQL filter precedes reply keyset/lookahead and
selected cursors bind topic, viewer, status and exact Channel ID/revision/
candidate inventory. Parent audience gates and current recheck remain.
GraphQL public/authenticated lists, native aggregate/continuation and
current/quote revision facts now use that selected owner; independent
authoring retains saved translations. 376 Rust cases, eight source guards,
four negative source mutations and native SSR/selected server profile
compiled successfully. Locked FBA remains 71/48/104/4. Remaining REST,
widget preview, historical quote delivery, persisted scoped sitemap and
canonical Forum ports remain open; no live Channel CAS/cache or PostgreSQL
execution claimed.


Forum independent REST/GraphQL owner and historical quote publication
(2027-01-02): independent owner reads and command facts no longer consume
Tenant defaults; explicit independent authoring and neutral presentation
fallback remain distinct from Channel publication. Public historical quote
REST, GraphQL and native SSR bind the exact saved revision locale to the
selected Channel before owner snapshot retrieval, preserve current audience
and immutable publication evidence, and never substitute a different
language. 409 Rust tests, eight source guards, four new source mutations,
native SSR/selected server compilation and locked FBA table passed. Remaining
widget preview, member-card presentation, persisted scoped sitemap and
portable Forum ports are separate. No live PostgreSQL or deployed evidence.


Forum selected Widget Preview (2027-01-02): admitted StorageScope and exact
host Channel policy in REST/native Admin; independent preview remains
neutral. Shared exact Topic translation SQL and hydrated audience recheck
before offset/count; existing exact Topic and Reply audience owners deliver
details and streams. Shared ReplyCursor envelope handles selected syntax and
owner scope validation without another cursor implementation. 382 Rust
tests, seven source guards, eight mutations, native Admin/Storefront SSR and
selected server compiled. Real approved reply fixtures replace fake counter
updates reconciled by DB triggers. Locked FBA 71/48/104/4. Member-card
presentation, persisted scoped sitemap and portable Forum ports remain;
broader property/deployment evidence guards retain pre-existing failures.


Forum selected member-card and native Topic continuation (2027-01-02):
admitted StorageScope and defining Profiles audience/selected presentation
hints, privacy-qualified statistics and avatar identity; no duplicate
audience enum or Tenant default. GraphQL author projections preserve admitted
storage; native public and personalized continuation now use the initial
page's Channel/revision cursor scope and selected Taxonomy binding. Required
URI locale validation remains typed before the shared proof gate. 380 Rust
cases, eleven source guards and 25 source regression/mutation cases passed;
native SSR/selected server compilation passed. FBA unchanged. Next sitemap
boundary is the shared SEO owner: SeoTargetSitemapRequest currently lacks
Channel scope, foreground and background enumeration both use tenant-wide
defaults. Bind candidate requests and persisted job/file identity to selected
Channel/revision, preserve independent inventory and reject stale/foreign
public delivery. No Forum-local workaround. Portable Forum ports,
channel-scoped write/engagement facts and live evidence remain.


SEO selected sitemap candidate contract (2027-01-02, verification pending):
admitted StorageScope, exact selected Channel/revision and configured
language proof replace tenant-default candidate request. All five owner
modules (six providers including Forum Category/Topic) consume the common
bounded exact public batch owner for selected candidate materialization;
fallback copy cannot establish canonical or alternate URI. Foreground,
background and live-refresh collectors now share the canonical URL
composition and selected proof validation. Source guard, five mutation cases
and related Forum/Taxonomy/SEO source guards passed. Rust group stopped to
avoid local memory exhaustion; tests and selected compilation remain pending,
no verified change in FBA counts claimed. The next boundary is persisted
job/file identity and selected Channel/locale host delivery; the existing
unscoped generation/refresh is not declared migrated.


Sequence (remaining implementation and verification):

1. Native owner and migration source implemented as above; retain real
   migration/owner evidence and verify the installed PostgreSQL release
   before declaring this stage complete.
2. Host HTTP and WebSocket selected delivery now resolve Channel first and
   bind the exact verified language projection. Finish independent admin and
   channel-scoped authoring: use explicit canonical locale for independent
   translations without publication authority; do not introduce a global
   language registry or require an unrelated Channel for locale-independent
   operations.
3. Cart and Order Tenant-port edges replaced by Channel; standalone and
   mounted attached Flex use selected independent operation locale.
   Tenant native language transaction trait removed. Preserve
   exact authoring locale, transactions, parent fences,
   rollback and receipt replay. For live write admission use the selected
   Channel-owned transaction participant when appropriate. Remove the
   obsolete shared Tenant publication metadata in the coordinated platform
   release; do not retain a parallel authoring implementation.
4. Migrate Pages, Translation, Commerce, Products, routing, deferred
   WebSocket admission, caches, workers and both client stacks; replace
   Tenant language administration and public schema fields, preserve
   owner-local translations and historical receipts. Remove active Tenant
   language storage/authority once the coordinated release is verified.
5. Prove independent language policies for the same project, single- and
   multi-project routing with unchanged modules, exact authoring refusal,
   CAS, rollback, replay and cache/WS invalidation. Recalculate the FBA
   table from locked Cargo metadata; no new application Tenant language
   dependency and no weakened namespace/security constraints.

### Product and Groups → Taxonomy

On 2026-12-19, the [Taxonomy owner read suite](../../crates/modules/rustok-taxonomy/tests/owner_read.rs)
passed on SQLite (6 executed). The portable read rejects invalid locales
even for empty batches, preserves tenant and locale fallback, and hydrates
a term through Product's catalog consumer on a separate SQLite database.
The base ports dependency tree excludes the owner runtime, database drivers
and gRPC. This run covers reads only; it is not evidence for the
server-selected factory, writes, remote deployment or scaffolding.

The same day, the [Distribution Product → Taxonomy suite](../../crates/modules/rustok-distribution/tests/product_taxonomy.rs)
passed all 8 tests on a clean SQLite build. The native Product adapter returned
the same term UUID across committed requests, and a failure in Product's
tag-link insert after Taxonomy created a term preserved the predecessor
Product revision and link while removing the new term. This closes those
SQLite transaction cases, not server factory selection or the Groups path.

On 2026-12-20 the [Groups embedded binding tests](../../crates/modules/rustok-distribution/tests/groups_taxonomy.rs)
verified the existing directory and creation path against the selected host
provider on SQLite: foreign-tenant and foreign-module categories are
rejected, and a valid Groups category is hydrated. The existing tag port
was exercised directly through the selected factory: it reused the committed
term ID, resolved a provisional tag only in the open transaction, and no
longer saw it after caller rollback. This is port evidence, not a new
Groups tag command or proof of a group-level tag mutation.

The [PostgreSQL Taxonomy contention suite](../../crates/modules/rustok-taxonomy/tests/route_registry_contention_postgres.rs)
verified that an embedded owner call in Product scope and an owner tag
call in Groups scope share a transaction fence before either can take global-tag row
locks in a competing order. The waiting caller retained its requested output
order and resolved the same committed term IDs. A source review also confirmed
that [Product schema policy](../../crates/modules/rustok-product/src/services/catalog_schema_service/policy.rs)
and the [Taxonomy Category hierarchy](../../crates/modules/rustok-taxonomy/src/category_hierarchy.rs)
use the same PostgreSQL tenant key.

On 2026-12-20 the [cross-owner PostgreSQL move test](../../crates/modules/rustok-distribution/tests/product_taxonomy_postgres.rs)
passed with the Taxonomy migrations and a minimal Product membership fixture.
The actual Product move command waited at the advisory lock while Taxonomy
committed a move of the same Category. It then rejected the stale owner
revision, retained the committed placement, and accepted a freshly confirmed
no-op without advancing the revision. This verifies the embedded hierarchy
boundary, not a fully migrated server deployment.

The Product → Taxonomy SQLite suite passed again (8/8). For provider
selection, source review traced [host assembly](../../apps/server/src/services/host_runtime.rs)
into [commerce composition](../../apps/server/src/services/commerce_provider_runtime.rs):
a selected host factory wins over the server factory, which in turn wins
over the in-process fallback. The focused server test
`uses_host_selected_product_taxonomy_factory_before_server_default`
passed with `--no-default-features --features mod-product`; it executed the
selected host factory through server composition and did not invoke the
server fallback. The two build fixes were test-only: feature-gate the
Product/Flex fixture and complete the Outbox runtime fixture.

The embedded Product and Groups → Taxonomy queue entry is verified.
Keep transaction-bound writes co-located. Remote transport, generated
consumers and full deployment each need separate evidence.

| Consumer path | Existing boundary | Verification and remaining scope |
| --- | --- | --- |
| [Product](../../crates/modules/rustok-distribution/src/product_taxonomy_port.rs) | `read_term_names` uses a portable contract. `resolve_term_names_in_tx` and `ensure_product_tags_in_tx` share the caller transaction. | **Verified on SQLite:** [portable reads](../../crates/modules/rustok-taxonomy/tests/owner_read.rs) (6/6), including tenant scope and locale fallback, and [embedded Product binding](../../crates/modules/rustok-distribution/tests/product_taxonomy.rs) (8/8), including repeated tag creation and rollback after tag creation. The [server composition check](../../apps/server/src/services/commerce_provider_runtime.rs) verified host-factory precedence. The embedded hierarchy check passed on PostgreSQL; no remote claim. |
| [Groups](../../crates/modules/rustok-distribution/src/groups_taxonomy_port.rs) | `load_categories`, `resolve_term_names` and `ensure_group_tags_in_tx` call the embedded owner. | **Verified on SQLite:** real Groups category admission and directory hydration; direct tag-port reuse, read-your-writes and caller rollback. The current Group commands do not call the tag writer; no new business command is part of this migration. |
| [Taxonomy](../../crates/modules/rustok-taxonomy/src/embedded_owner.rs) | The same owner serves both consumers. | Groups category visibility is verified on SQLite. Cross-path tag lock ordering is verified on PostgreSQL. The embedded cross-owner Category hierarchy contention case also passed on PostgreSQL. Keep transaction-bound writes co-located. |

### AI → Order

[Distribution](../../crates/modules/rustok-distribution/src/ai_order.rs)
selects the embedded Order reader only for an admitted AI/Order composition
and enabled tenant intent. [The Order port](../../crates/modules/rustok-order/ports/src/tenant_status.rs)
owns the tenant-wide read check and the six-field status projection. The
request ceiling and persisted authority must independently allow tenant-wide
access; current role and grants are resolved before the Order query. The
contract does not add an order mutation, remote transport or a generated
consumer.

On 2026-12-20 the [embedded binding tests](../../crates/modules/rustok-distribution/src/ai_order_tests.rs)
passed on SQLite (2/2). They use the actual Order status query, persisted RBAC
and composition/settings readers, with a test tenant-policy reader. Test
cases cover required owners, current tenant-wide access, own-row denial,
cross-tenant isolation, role downgrade and revoked grants on a subsequent
read, opt-out, disabled owners and unresolved legacy integration intent.
The Order scope regression also passed: a tenant-wide result requires both
authority snapshots to support it. Only the six documented fields reached
the status consumer; no model was called. This closes the embedded read boundary, not deployment or remote
transport.

### AI integration admission

The embedded Distribution host mounts the registered Blog, Product and
Media factories. Admission combines the selected Modules profile, effective
tenant policy, AI intent and current persisted RBAC grants. A successful
prepare or preflight does not authorize a later write by itself.

Binding acceptance covers inherited defaults, tenant opt-out and revocation
without replacing the admitted request. Blog enforces editorial scope and
draft state; Product preserves its write-call requirements and rejects a
projection outside the expected tenant and product; Media rejects invalid
localized input without storing an asset. The tests use real SQLite settings,
composition and grants with a fixture effective-policy reader. Blog and
Media use their embedded owner services. Product uses a controlled read
projection and its embedded command port for the write admission check.
On 2026-12-20 the scoped Distribution test run passed 6/6: four tests
for Blog, Product and Media, plus both Order regressions. These checks do
not qualify a remote endpoint, an old installation's cutover, or provider
execution and billing.

### Standalone Blog scheduled writes

The CLI host and integrated server share [transaction admission](../../crates/modules/rustok-distribution/src/static_write_admission.rs).
A host-selected provider takes precedence over the standalone fallback. Auth
locks the active tenant, then Modules checks the verified serving composition
and tenant policy on the same transaction. An explicit serving version must
match the compiled owner. A retained tenant override cannot restore a module
removed from the serving selection.

Blog owns status and schedule checks, the publication and the outbox event.
An outbox failure leaves the draft due and rolls back the admission cursor;
a retry commits one publication and one event. The SQLite verification checks
both host adapters (four Distribution tests and one integrated-server test on
2026-12-20). It does not certify PostgreSQL lock contention or a live
deployment.

### Product and Channel → Index

Product owns record and locale revisions, replay and absence. Channel owns
channel revisions, tombstones and the generation behind identity snapshots.
Distribution composes the owner contracts for the shared PostgreSQL snapshot;
Index owns derived rows, query execution and delivery acknowledgement. The
SalesChannel bridge registers its owner freshness predicate even when Product
is not selected. A stale or deleted Channel does not affect a page or exact
count while its old projection still exists, and a refreshed row is visible
again once its revision matches.

On 2026-12-20, two composition tests and seven disposable PostgreSQL 18 tests
passed: Channel outbox retry and tombstone replay, same-snapshot Channel
identity and Product convergence (including restart), Product locale absence
under an owner change, root freshness, and linked-target filter/order/count
parity after restarting the query runtime. This closes the embedded owner
binding only. The standalone ProductVariant replay port is unchanged; neither
this port nor the embedded tests authorize storefront serving across separate
owner databases.

### Localized records → Index

The owner decides exact locale, revision and publication. Its single-record
snapshot can contain a published copy and a withdrawn copy at the same
revision. Distribution binds and maps those rows, combining owner-published
SQL with Modules discovery policy for embedded queries. Index validates the
batch, registers the schema and persists the revisioned mutations. The
listener acknowledges only after that succeeds; a retry keeps the original
source identities for any copies already committed.

A disposable PostgreSQL 18 test used a fixture owner with real Index and
Outbox migrations, query runtime and acknowledged relay. An edit and locale
withdrawal after enqueue made both stale candidates disappear from their
exact pages and counts. A behind owner was refused. An injected Index failure
left the event pending after one locale committed; retry persisted the
tombstone and finished without duplicating inbox receipts. The owner adapter
also projected only the remaining published copy to Search. This verifies
the embedded contract, not remote browse, a production rollout or generated
scaffolding.

### Inventory and Pricing → Index

Inventory supplies stock revisions, channel quantities and retained deletions.
Pricing supplies admitted base prices or explicit absence for the exact tenant,
Channel and currency. Distribution maps these facts and preserves their source
identities; Index owns the atomic write of each projection batch and its
inbox receipts. The scheduled Pricing refresh uses the same apply boundary
as the explicit refresh. It completes Pricing work only after each configured
scope verifies and commits the exact current Index rows or tombstones. An
earlier terminal receipt, by itself, cannot complete a pending refresh.
The Pricing lease and revision-checked completion remain with Pricing.

These are non-serving projection and comparison contracts. They do not
replace synchronous owner reads, promote cross-database storefront reads, or
change stock, pricing, or checkout rules. See the [Inventory bridge](../../crates/modules/rustok-distribution/docs/inventory-index.md)
for the replay and separate-store publication boundaries.

The local suite passed 17 Inventory tests, including four against disposable
PostgreSQL 18. Inventory replay resumed after worker restart; delayed changes
and deletions excluded old stock from pages and exact totals. Nine Pricing
cases on PostgreSQL covered scoped prices and tombstones, stale prices before
ordering/counting, the selected storage identity and sweep cursor recovery.
A failed second price scope left work pending. When the already-applied first
scope no longer matched its receipt, retry still did not complete that work.
Restoring the exact copy let retry commit the remaining scope and acknowledge.
Three PostgreSQL regressions passed for same-Variant price ordering, independent
store stock/price comparison before pagination, and native Search rebuild and
events. The server sweep wiring was traced; no live rollout or remote serving
was enabled.

### Marketplace Listing → Index

Listing owns buyer eligibility and resolves the exact tenant, seller, market,
Channel and Product-admitted Variant batch. Seller owns operational
eligibility. Listing rejects an owner transaction that cannot hold repeatable
row locks; a missing listing is different from unverifiable current terms
or a retained withdrawal. Distribution only maps admitted observations to
Index mutations. Index registers the projection and commits rows or
tombstones with their original revision-derived inbox identities. A matching
receipt without the current row or tombstone is not proof of freshness.

The explicit separate-store adapters verify the selected PostgreSQL
destination before writing or shadow reading. The combined comparison checks
the whole candidate set in one Index snapshot before page and exact count.
There is no buyer-facing route or default provider cutover.

A local PostgreSQL 18 run used a separate Listing/Seller database and an
Index destination with no Listing/Seller tables. It compared native and
shadow matches and the resulting ordered pages, cursors and exact counts.
The scenario refused cross-tenant and wrong-scope publication, the wrong
Index storage or a shadowed Index table, and unsuitable owner snapshots.
An injected second-row error rolled back the batch and receipts. Duplicate
publication did not add receipts, and a stale row with an intact old receipt
could neither publish nor pass the shadow comparison. Seller suspension,
terms changes and archival refused stale pages until the matching revision
or tombstone landed. The existing price-order regression passed separately,
and the Listing owner suite passed all 11 tests, including its native
PostgreSQL buyer-scope test.
This closes the owner-binding queue's last row without enabling public
serving. Generated-consumer acceptance remains in
[Native scaffolding and public contracts](#native-scaffolding-and-public-contracts).

### Order and dependencies

P0–P9 coordinate different owners. Stages A–C below describe the engineering
work within each selected boundary. D–G are conditional extraction pilots.
Apply security, data migration, compatibility, failure and recovery checks at
every step. Existing bounded work can provide evidence for several rows.
Apply these steps to one operation at a time. P0–P5 cover the applicable
embedded work. An internal consumer can finish its contract migration
without an external release. Apply P7 whenever a client is affected.
P6, P8 and P9 cover the corresponding package and catalog claims.
Record an explicit reason for every inapplicable step.

| Step | Prerequisite and owner | Deliverable and exit condition |
| --- | --- | --- |
| P0 · Baseline (A) | Named owner and consumer | Complete the [evidence matrix](#baseline-matrix) for the chosen scope. Classify every dependency and record who owns each open change. |
| P1 · Contracts (B) | P0, API, Core, FBA, Runtime and affected owners | Separate portable types from native execution only where required. Client builds exclude owner runtimes and drivers. Inspect actual feature graphs and test authority and error mapping. |
| P2 · Reference operation (B/C) | P1, consumer, owner and Distribution | Execute the selected operation through its real consumer. Use the [Accounting pilot](#first-command-through-the-selected-provider) as the example for commands. Compare an enabled transport against the same owner's embedded operation, as in the [Product profiles](../../crates/modules/rustok-product/docs/implementation-plan.md#fba-deployment-scope-review-2026-11-06). |
| P3 · Extensible capabilities (B/C) | P0–P2 for each required contribution | Prove typed registration, authorization, withdrawal and compatibility. Use the [baseline matrix](#baseline-matrix) and design the consumer contract for [Index M9.6](../../crates/modules/rustok-index/docs/implementation-plan.md#public-index-and-query-graph-contracts). The native `dispatchable_offers` reference and a host-only relation probe using the portable supplier passed on PostgreSQL. The supplier also compiled outside the workspace against pinned source. A host-only v2 rehearsal verified promotion, cursor fencing and retained data after omission and rebinding. Independent package admission, consumption and lifecycle remain open. Record unavailable capabilities explicitly. |
| P4 · Domain isolation | P0 inventory and accepted replacement contract | Use the [owner-port queue](../modules/module-presets-plan.md#89-distribution-owner-port-migration). Preserve shared transactions and SQL snapshot guarantees. Remove replaced calls and duplicate policy in each converted slice. |
| P5 · Composition | P3 and P4 for the selected operation | Retain reviewed bindings and deterministic generation. Prove required, optional, disabled, missing, incompatible and ambiguous providers. Compare hand-edited files for a new provider. |
| P6 · External lifecycle | P5 and an admitted package profile | [Modules](../modules/module-control-plane-consolidation-plan.md), build and verification workers, SDK and Sandbox prove installation, update, revocation, drain, data retention and restore for the profile. |
| P7 · Client integration | P5 and the relevant P6 surface | [FFA and client owners](../UI/module-package-architecture.md) prove mounted routes, actions, denial and locale parity for supported hosts. Display selected and observed topology separately. The [generated client checks](../../xtask/docs/implementation-plan.md#public-contract-migration) passed the Next Admin and Web-bound Next storefront browser routes with fixture APIs and Leptos Admin SSR native HTTP/render tests. The storefront covered two Channel hosts, pagination, locale, denial and withdrawal. A reduced native build exposed missing generated schema-feature wiring; registration is corrected and the omitted/selected dependency trees are checked. Mounted Next and embedded Leptos storefront SSR passed 1/1 on the same live PostgreSQL owner, with publication/edit/withdrawal, exact locales, ranked Search, Channel and discovery denial/recovery, and settled Index/Search deletions. Both mounted Admin hosts passed 1/1 on the same live PostgreSQL owner: real login, Next stale revision rejection and publication, scriptless standalone Leptos edit and withdrawal, shared owner settings, English/Russian UI and disable/re-enable. The standalone document path uses GraphQL. Current embedded Admin serves a CSR/WASM document, not SSR hydration. The real embedded browser and direct native HTTP contract passed 1/1 on PostgreSQL, including transport parity, revision rejection, corrected generated settings mount, settings, locale and denial/recovery. An explicit embedded hydration bootstrap now passed 1/1 on the real PostgreSQL host: guest SSR login DOM retained its identity under the same CSP nonce, browser-native Auth and generated record writes used the selected native transport, and tenant disable/re-enable was verified. The Auth-owned document binding now has a comparison-only per-document marker and a browser-local one-generation admission; 88 Auth SSR unit tests and 4 external-consumer contract tests passed, including rotation, foreign identity, changed permissions, expired/unverified scope, disposal and no credential serialization; the default profile passed 63 tests and WASM hydrate/CSR compiled. This is the contract prerequisite, not protected-content hydration. The mounted opt-in Admin fallback now passes native document authority on PostgreSQL 18.7 (1/1 Chromium): tenant-scoped cookie exchange, canonical HTTP admission and final scope revalidation, private nonce-bound marker, no marker on speculative/foreign/duplicate/revoked cookies or excluded routes, and existing native record operations. The run exposed dormant Blog/Forum grants in Auth session receipts; the Auth publication path now filters them through the same active module policy. REST, GraphQL and direct-cookie login/refresh and native BFF login receipts matched the current-user endpoint. The shared server-only native read scope now explicitly distinguishes canonical HTTP POST admission from an embedded document GET continuation. The document provider captures the original direct request lifetime (the same state used by artifact callbacks), re-enters it for asynchronously polled reads, masks host-global authority and repeats canonical credential/role/policy checks before and after the read; refused results are discarded. Generated local and FBA record/list/settings adapters and the host module-navigation read use that scope. All 159 server-feature API tests passed. Both freshly generated Admin owner profiles passed 35/35 SQLite SSR/native HTTP tests (17 local and 18 FBA), including real asynchronously fetched list/detail data and no HTML/resource serialization on missing admission or post-read refusal, using a fixture continuation. Scaffold tests passed 97, two ignored; the matrix CLI now builds in a disposable target to prevent a cached binary from using a different checkout. The reduced real server passed 24 scoped tests, including canonical native admission in a spawned task, changed credentials, durable SQLite session revocation during a read, scope completion/cancellation, tenant deactivation and static-grant drift. Next Admin fixture browser passed 1/1 with both generated owners present. The Auth-owned `DocumentAuthHandoff` now observes the canonical browser provider to compare the server marker once after the initial restore; a mismatch, generation/projection change or explicit owner-data refusal permanently retires the observation. The embedded App reuses the bootstrap owner rather than creating a second lifecycle. The 89 Auth SSR unit tests and four external-consumer tests passed; the default profile passed 63 tests. The freshly built embedded server and WASM passed 1/1 on PostgreSQL 18.7 with Chromium: the browser independently matched the marker with one cold refresh, retired a document whose HttpOnly cookie was replaced by a new direct session for the same actor before hydration, continued through fresh native authorized reads, and admitted only a genuinely new document. Sign-out retired the prior observation. Guest login DOM hydration and native generated-owner read/edit/publication and tenant disable/recovery remained green. The Modules document-policy port now binds the tenant, document nonce, exact enabled set, owner policy revision and the bracketed durable composition/lifecycle/static-intent continuity. Cached or unsupported evidence is refused; the direct-only native browser comparison publishes no raw revisions or disabled identities. API tests passed 256/256 across server and default profiles, and nine reduced-server policy tests passed, including SQLite durable disable/re-enable despite unchanged final availability. The rebuilt embedded server/WASM passed 1/1 on PostgreSQL 18.7 with Chromium: independent post-Auth policy match, minimal no-store native response, denial of ambient-cookie and malformed-nonce requests, no policy fetch after replaced Auth lineage, and same-session disable/re-enable with unchanged final enabled slugs but terminal rejection of the old document. A deliberately unavailable comparison response also retired the observation without replay; fresh native owner reads and new-document admission remained green. Guest login DOM hydration, native generated-owner edits/publication, disable/recovery and sign-out passed. The shared native document read projection now binds the typed filter/detail request and entire ordered result to the original nonce, direct tenant/actor/session, owner module/operation and requested/fallback locale. The generated local and FBA Admin comparison-only list/detail operations reuse the existing owner reads under the original scope, without transport fallback. The caller must match both the marker and exact initial typed value. API tests passed 263/263; scaffold unit tests passed 102, two ignored. Fresh generated local and FBA Admin packages passed 39/39 SQLite SSR/native tests and 2/2 PostgreSQL 18.7 profiles (each with isolated native HTTP and async SSR databases), matching the actual owner read with the exact SSR resource and discarding computed title/binding after scope refusal. Changed session, query, membership, count, locale and owner revision refused reuse; no raw authority facts were published. The Next Admin fixture browser passed 1/1. Canonical serialized equality (not consumer-specific domain equality) was additionally verified, and the same unedited packages passed the 39 SQLite and two PostgreSQL profile tests again with that final API. Both generated hydrate WASM packages compiled; neither normal browser dependency tree includes owner runtime or DB drivers. The generated record Admin owner now explicitly opts its declared records child path into the host document-read registration. The experimental host prepares the exact successful read and policy under the original document scope for the existing App; the browser independently compares Auth, policy, exact owner read and policy continuity before hydration, or discards old HTML/serialized data and mounts fresh under the existing Auth owner. The first supported profile is the exact declared child URL without query; other routes remain deferred. UI Core, manifest and scaffold unit tests passed 177, two ignored; generated architecture registration passed after relocating preparation to the correct FFA layer. Mounted opt-in protected records SSR DOM identity/retirement passed two consecutive unchanged Chromium runs on PostgreSQL 18.7 with a freshly generated dual owner. The exact server request-local read may replay during Leptos resource discovery; browser consumption remains one-shot (55 UI Core tests passed). The reduced composition no longer publishes absent Blog/Forum legacy permissions as core (8/8 scoped RBAC availability tests passed). Live Auth transport parity, original DOM identity, changed session, policy ABA/unavailability, tampered and changed owner data refusal, and native editing/publication/disable/recovery/revocation passed. An earlier replacement-session fresh read failed to load, not reproduced in the diagnostic and two unmodified passing runs; root cause remains unproven. Scope is the opt-in records child only; Two real server processes sharing PostgreSQL 18.7 and a keyring passed the opt-in `--replica` matrix 1/1: discarding a committed protected SSR GET cookie response and replaying on the other process returned the same successor and newly rendered owner data/markers; reversing the process order for a BFF refresh retry preserved cookie and actor/lineage. The complete browser matrix passed afterward. This establishes same-build HTTP/BFF retry only. The explicit admin-hydrate/server-hydrate release planner now rejects omission of declared modules and registration includes generated native opt-ins. Manifest tests passed 31/31, scaffold tests passed 102 with two ignored, and worker plan tests passed 5/5. Fresh generated owner packaging produced a 34 MiB optimized WASM with a single JS/WASM/snippet directory fingerprint; optimized native release compilation passed. Production startup correctly refused the local browser-smoke database. With the same packaged client assets, two real debug native replicas on PostgreSQL 18.7 passed 1/1 Chromium: immutable and ETag/304, stylesheet no-cache, unknown fingerprint 404, exact DOM hydration/retirement, and the full same-build SSR/BFF lost-response and owner operations matrix. The explicit packaged-client profile is verified, not production runtime deployment. Production infrastructure rehearsal, mixed-version/browser failover, late cookie delivery, and external lifecycle parity remain open. The default embedded CSR release remains unchanged; storefront classic SSR does not require hydration. |
| P8 · Independent package | Required P3–P7 cases for one named profile | Build from a separate repository using released or pinned public inputs. Use [the external procedure](../backend/module-backend-verification.md#external-contract-evidence) to close M9.6 for Index or the corresponding owner case. No inherited claims across profiles. |
| P9 · Package catalog | P8, Modules and operators | Verify immutable publisher and release lineage, dependency resolution, selective download, update, trust withdrawal, recovery and bounded catalog costs. Retain only selected dependencies in the runtime. |

### Native scaffolding and public contracts

**Open, owned by xtask and the affected capability owners.** Include
`cargo xtask scaffold` and `cargo xtask module new` in P1–P5. Start with
the first published operation. Define and stabilize the owner contract
before adding or changing scaffolding: document supported inputs, authority,
errors and transaction guarantees, then verify them at the owner boundary.
Only then migrate the template and exercise a newly generated consumer
through the selected binding. Record owner-contract and generated-consumer
evidence separately. When a provider moves to a public contract,
check the templates that consume it in the same migration. Otherwise the
next generated module can restore a dependency just removed from a migrated
owner. Track implementation and fixture results in the
[scaffolding plan](../../xtask/docs/implementation-plan.md#public-contract-migration).
The first P1 slice is the headless localized `RecordPort`: the embedded
profile is selected explicitly, without transport, while private records
and the existing service profile remain separate controls.

| When | Required result | How to verify |
| --- | --- | --- |
| P1, contract definition | A local operation stays local. A published embedded operation can use the owner's nested `ports/` without selecting gRPC or a service. | [Localized RecordPort evidence](../../xtask/docs/implementation-plan.md#public-contract-migration): 3/3 affected profiles passed locally and a separate Cargo consumer compiled against the ports package alone. The compact separate-process gRPC case also passed with two isolated PostgreSQL databases, including timeout before commit and receipt replay after restart. This is not evidence for publication, other owner contracts or independent release. |
| P2–P4, consumer migration | Generated callers use supported owner contracts. The embedded public title page uses the [Index-owned browse port](../../crates/modules/rustok-index/ports/README.md#embedded-public-localized-browse). Ranked public search uses the [Search-owned port](../../crates/modules/rustok-search/ports/README.md#embedded-public-ranked-queries). Public detail optionally uses the [Cache-owned port](../../crates/modules/rustok-cache/ports/README.md#embedded-public-record-cache). Other Index/Events operations keep their remaining owner gates. | Run the generated consumer through the [selected binding matrix](../../xtask/docs/implementation-plan.md#public-contract-migration). Compare authorization, publication, pagination, retry and recovery with the original operation. |
| P2, remote RecordPort recovery | A committed edit can be recovered after a lost response without writing it twice. | [Generated RecordPort evidence](../../xtask/docs/implementation-plan.md#public-contract-migration): the compact and publication-capable gRPC services on PostgreSQL both committed a title edit before the caller timed out. The original key returned the committed result; a fresh key with the stale revision was rejected. This is operation-specific, not external lifecycle evidence. |
| P2–P4, Events binding | The embedded generated owner publishes both Index and Search refreshes through the host-selected Events writer in the owner transaction. | [Generated Events evidence](../../xtask/docs/implementation-plan.md#public-contract-migration): 1/1 PostgreSQL/Iggy profile, rollback on second append, safe retry, Iggy acknowledgements, zero new `sys_events`. Standalone Outbox also passed a separate SQLite and two-database PostgreSQL/gRPC check: rollback, idempotent retry and three sealed facts drained by the relay. A separate two-database PostgreSQL run applied the standalone events to real Index and Search handlers: no acknowledgement during outage, scheduled retry, edit, withdrawal and late redelivery without restoring withdrawn copies. The embedded owner also passed through a live separate Iggy broker to both actual projection handlers: locale updates and withdrawal reached storage, journal consumption resumed at the retained offset, and no event fell back to Outbox. This does not certify a gRPC owner on Iggy. |
| P5, composition | A new supplier using a supported extension point needs no manual edits to shared dispatch or Distribution. | [Build-selection evidence](../../xtask/docs/implementation-plan.md#public-contract-migration): 2/2 Distribution compositions passed with the generated owner selected and omitted. Its Index/Search registrations and migrations appeared only when selected; failed validation restored all generated and edited files. The embedded storefront also passed per-tenant disable and in-flight revocation on SQLite and PostgreSQL. The same generated-provider matrix passed the required-provider checks: absence, tenant disable, incompatible version and duplicate definition are refused; a compatible enabled provider is admitted. |
| Cross-cutting checks | Keep working service, CLI and UI profiles under their existing contracts. A new module appears in the [inventory](#public-contract-migration-by-module) with its actual evidence. | Exercise applicable client paths under P7. Reserve P8 independent-provider claims for a separate repository. |

For each change list the affected generator profiles before testing.
Report passing profiles / affected profiles separately from existing
owner migration. Target 100% with zero manual repairs to generated code.
Skipped cases remain open. Existing modules keep their own migration rows.
Never regenerate over an existing owner to bring its code up to date.

### Public contract migration by module

**Current declaration snapshot (2027-01-01, local base `9e8bd02bcb`,
including Commerce's portable Payment read, command, checkout, admission fence, first collection binding, removed redundant executor, selected Marketplace Payment projections, normalized event snapshot, observer and processed-event read contract, Cart portable DTO/context projection, pricing observation, read/write traits and single guarded checkout/promotion execution, and prior Order command cut):**
71 native owners, 46 nested `ports/` packages,
99 foreign portable import pairs and 6 foreign owner-root pairs (Alloy → Modules and AI → Alloy owner-roots have been removed). The [live table](#stock-core) and scope totals below match locked
Cargo metadata. These are declaration and inventory counts, not a
percentage of operation-level conformance or a count of fully migrated
owners. Commerce's Inventory checkout pair and pure channel visibility now
consume the defining portable package, including authoritative optional host
selection and independent read-only availability. Return-restock now also
receives the selected public owner port rather than constructing Inventory
from Product proof inside Commerce; the owner reports fresh tracked
admission, absence is refused, and recovery retains exact stored identity.
The restock packet passed 814 scoped Rust cases and 47 source regressions;
one previously reproduced Order state conflict and five ignored remain.
The selected server check was interrupted during concurrent builds;
the real host regression is not executed.
Shipment preparation and borrowed transaction movement now also use one
host-selected owner contract; neither withdrawal nor a standalone preparation
binding grants movement. The shipment packet passed 823 scoped Rust cases
and 55 source cases, one unchanged Order state conflict and five ignored;
real host regression not executed during parallel builds. Checkout cancellation
and compensation now use one host-selected native Inventory transaction
participant, including saved-allocation verification and residual proof.
The Commerce normal/build graph excludes the Inventory root; it remains
dev-only for explicit fixtures. This removes one owner-root declaration,
not an independent remote transaction claim. 858 scoped Rust successes and 86 source cases; same Order state conflict and five ignored. Locked standard and marketplace-financial normal/build graphs exclude Inventory even transitively; initial selected host check interrupted by desktop disconnection; the subsequent lifecycle cut passed the selected server production library check. 797 scoped tests passed
after targeted fixture reruns; one previously reproduced Order state conflict
remains, three ignored; isolated portable 7/7, strict Inventory lint and
architecture/table guards pass. Real selected server test not executed.
Commerce → Fulfillment has begun with the selected optional public lifecycle
reader: native construction remains in host composition, real HTTP/mounted/raw
GraphQL, Order projection/cancellation and return decisions refuse a withheld
binding instead of falling back to local storage. 721 scoped Rust successes,
one previously reproduced Order conflict and four ignored; source boundaries,
strict Fulfillment FBA and declaration table pass. Selected server
production library check passed (including the prior Inventory host cut).
Real host regression authored, not run. Public DTOs remain unchanged;
the root remains for shipping option/command and native orchestration surfaces.
The shipping-option catalog now uses the selected optional public read
pair and its administrative commands a distinct selected public writer.
Commerce HTTP/GraphQL and Cart selection/enrichment no longer reconstruct
the concrete shipping owner; the registered writer validation resides in
the defining portable package, with existing native receipts/revision
CAS unchanged. Fulfillment root remains for other operations; no
declaration count change. 745 scoped Rust successes, four ignored and
the same Order state conflict; selected read/write withdrawal regression
and focused source/architecture checks pass. Selected server production
library compilation passed, including the Cart dispatcher. Real host
regression authored, not executed.
Fulfillment's lifecycle/create/recovery command traits, inputs, requests
and provider result shapes now have defining public types. The host
selects separate optional writers and owns native command composition;
raw/mounted GraphQL and HTTP consume those selections, with no default
local creation through the detached manual-create path. The native
journal, carrier operation, receipt and shipment transaction remain
unchanged. Fulfillment root remains for checkout/provider/explicit
native factories; declaration counts unchanged. 741 scoped Rust successes,
59 source mutation cases, four ignored and the same prior Order conflict;
selected server production library compilation passed.
Checkout fulfillment ensure/adopt and recovery now have one defining public
execution trait and DTO package. Host selection passes the same optional
authority into checkout and exact completed-set reads; missing selection
refuses fresh effects and recovery, while contradictory replies require
reconciliation. Native operation anchor and plan identity unchanged. Legacy
one-shot checkout/provider/native factories retain the Fulfillment root;
declaration counts unchanged. 732 scoped Rust successes, 13 source mutation
cases, two ignored and the same prior Order conflict; selected server
production library check passed.
Paid-order label event and sweep now consume one selected portable recovery
queue/retained-key retry capability. The host publishes one optional authority
in activated extensions; queue scope, keyset progress and reply identity are
checked, with native journal and paid-operation admission unchanged. Provider
SPI/legacy native paths retain Fulfillment root; declaration counts unchanged.
718 scoped Rust successes, 48 source mutation cases, two ignored and the
same prior Order conflict; selected server production check passed.
Embedded return refund now consumes an explicit selected Fulfillment
lifecycle reader and shares the mounted bounded shipment history proof.
Withdrawal refuses before creating a return. Shipment item bound and
manual provider ID are now portable constants with native re-exports.
613 scoped Rust successes, 34 source mutation cases, two ignored and
zero failures in this packet; prior GraphQL Order conflict not rerun.
The subsequent cut removes the superseded one-shot checkout executor and
unused journaled wrapper from production and public exports; the canonical
staged executor is shared by transports and native integration fixtures.
Detached shipping readers no longer default to native owners; a first-attempt
Cart lifecycle refusal cannot compensate a lock it did not acquire.
Provider/native factories still retain the Fulfillment root. 97 source
mutation cases and 573 distinct scoped Rust successes, all 35 checkout scenarios;
two ignored and the prior Order GraphQL ship/deliver conflict. No deployment claim.
Commerce also removes the duplicate manual/lifecycle Fulfillment facade,
native provider registry label wrapper and redundant journaled service.
Actual mounted create and lifecycle operations use only selected public
owner commands. Canonical manual create now checks exact selected Order
scope and complete bounded shipment history, with typed error disposition
shared publicly. 707 scoped Rust successes and 53 source mutation cases,
two ignored and the same prior Order conflict; root remains only for
native/test composition and remaining compatibility imports.
Commerce then removes the Fulfillment root declaration from production.
The public consumer-owned shipment-stock capability is generic over the
host native transaction; owner-private correlated scope/token, atomic
movement and journal checkpoint remain in native Fulfillment. Explicit
test composition owns its native factories; no Commerce mounted registry
fallback or native query error path. Standard and marketplace-financial
normal/build graphs exclude Fulfillment, production Commerce check passed;
59 source mutation cases passed. Summary: 71 owners, 44 ports, 95
public/import, 11 owner-root. 858 distinct scoped Rust successes, five ignored
and the previously reproduced Order GraphQL conflict; native shipment
and reservation/order transaction cases pass. Production server `mod-commerce` check passed.
Commerce → Order now imports the existing defining portable package for
read/admin/post-order DTOs and the relocated checkout identity,
completion, compensation and settlement contracts. The native Order
engine retains durable identity, lifecycle, transaction and diagnostics
policy, while the mounted sanitizing adapters still mediate the actual
calls. Native creation/recovery and transactional cancellation remain;
the direct root count is unchanged. Strict Order FBA, portable
normal/build tree, source and declaration inventory checks passed.
Summary: 71 owners, 44 ports, 96 public/import, 11 owner-root.
472 scoped Rust successes, one ignored and no failures in this packet;
12 source regression cases passed. The prior GraphQL Order parity
conflict was not rerun. The locked Commerce marketplace-financial
library check passed.
Commerce now selects the Order checkout settlement writer at host
composition, using the public registration and authoritative optional
slot instead of constructing a local writer in the checkout stage.
Fresh checkout refuses an absent writer before effects, completed receipt
reads remain independent, and the selected reply must match the exact
scope/payment/economics before checkpointing. Removed the unused parallel
compensation executor; actual selected compensation now has static state
envelopes and its source guards inspect serving code. No declaration
count change; remaining native creation/confirmation/recovery and
transactional cancellation are separate cuts. 602 scoped Rust successes,
three ignored, all 92 GraphQL parity cases now green after correcting
the obsolete duplicate manual transition fixture. 12 source mutation
regressions and focused source guards passed. Locked production server
mod-commerce library compilation passed; native host test authored, cold
full runtime test build interrupted before execution.
Commerce now selects the read-only Order checkout projection using the
existing public package, with exact stored operation/Cart/Order/tenant
proof and a shared returned identity/lifecycle validator. Host-selected
absence blocks fresh and completed reads, independent of the settlement
writer. The unused recovery writer and old dual-hash/confirmation helpers
were removed; active creation/confirmation and native transactional
cancellation remain. No declaration count change. 606 scoped Rust
successes, three ignored, all 92 GraphQL parity passed, 91 source regression
cases passed. Locked production server mod-commerce library compilation passed.
Commerce now selects the Order staged lifecycle and durable identity
bundle at host composition. Pending creation returns actual persisted
Order identity, validates the exact frozen digest and response economics,
then Commerce adopts Inventory before selected confirmation. Confirmation
proves the exact operation/Cart/Order identity and refuses substituted
economics. Missing writer refuses fresh checkout; completed receipt
reads remain available through selected read authorities. No alternate
executor or new module edge; other native Order runtime consumers remain.
608 scoped Rust successes, three ignored, all 92 GraphQL parity cases,
92 source mutation regressions passed; production mod-commerce server
library compilation passed.
Commerce paid-label sweep now selects a bounded tenant-specific paid
subset reader from Order ports, without local Order DB access; activation
requires both the selected admission and Fulfillment recovery capability.
Checkout first Order binding requires exact selected persisted identity
and snapshot, before Inventory adoption; later checkpoints cannot
rebind the saved Order (conditional CAS), replacing repeated native
tenant-existence lookups. Removed unused native owner lookup wrappers.
The native transactional cancellation participant remains a separate
boundary. Declaration counts unchanged; 609 scoped Rust successes,
three ignored, 100 source mutation cases passed; production server
`mod-commerce` library check passed.
Commerce ordinary cancellation now consumes a selected Order-native
transaction contract defined in portable ports; preflight and final
transition use one authority, exact tenant/Order and final cancelled state
are checked, and missing authority refuses before peer effects. The
generic checkout and ordinary cancellation participants share the
owner-locked saved scope without ORM in ports. Native row decoding and
private effect error adapters stay with Order; host alone constructs the
compensation owner with the Commerce Inventory participant. The previous
Commerce native factory is retired. Declaration counts unchanged. 629 scoped
Rust successes, six ignored, 100 source mutation cases; strict layout,
architecture/table and selected cancellation source guard passed. Production
server `mod-commerce` library compiled; host test authored, not run.
Commerce Marketplace paid-event recovery now selects the existing checkout
Order projection with exact persisted operation/Cart/Order, frozen locale
and bound plan/snapshot proof. Activated listener, worker and HTTP/GraphQL
operator retry use a single selected financial runtime with this read;
withheld or contradictory evidence cannot post fresh ledger effects.
The raw native Order service/runtime forwarding was removed from all
Marketplace Commerce consumers. No new package or dependency edge.
514 scoped Rust successes with marketplace-financial enabled; no errors
or ignored cases. Marketplace capability and architecture/table guards passed.
Production server `commerce-marketplace-financial` library compiled.
Commerce post-order now has one selected return-decision/change executor.
Retired the redundant native PostOrder service and uncalled compatibility
entry; shared DTOs/typed port errors remain. Exchange refund terms always
bind to the Order receipt, for both REST and GraphQL. Refund shipment
admission occurs before the return intent; missing or contradictory
selected history cannot create a pending return. Raw post-order owner
errors and dead Order error mappers retired; Commerce journal storage
uses its own existing typed error and unchanged public operator code.
No new package or owner edge. 570 scoped Rust successes (three ignored),
106 source mutation cases and standalone transport guard passed; the
shipment refusal/replay fixture and preserved unit coverage passed.
Production server `commerce-marketplace-financial` compiled.
Commerce GraphQL complete Order/return/change reads now invoke the
selected reusable OrderReadPort directly at all ten call sites, without
the fake OrderService, raw OrderError conversion or Order task-local
bridge. Host selection and explicit fixture binding retain authority;
withdrawal wins over stale slots. Six shared portable response proofs
validate owner scope, filters, bounded unique pages and nested identities.
Storefront mutation admission and remaining orchestration reads use
the same selected read; exact detail NotFound alone returns null.
No new dependency pair. 605 scoped Rust successes, four ignored, all
92 GraphQL parity and new mounted/detached selection proof; 106 source
mutation cases and relevant guards passed. Production server
`commerce-marketplace-financial` library compiled.
Moderation now removes the two foreign owner-root pairs from
Groups and Forum. Groups has no direct foreign owner root; Forum retains
only its historical Flex DDL prerequisite. The targeted strict layout,
portable dependency graph, source guards and 463 distinct scoped Rust
cases passed (one stale ancestry fixture corrected). Five PostgreSQL
fixtures compiled without execution; full server/deployment proofs are
separate. Notifications now removes the three foreign runtime pairs from
Messenger, Groups and Forum through the same selected native factory registry;
the first 92 scoped Rust cases and the exact locked normal/build graphs,
architecture guards and source mutation checks pass. The actual targeted strict Notifications FBA layout
and isolated all-feature portable test pass. All seven Forum notification
integration cases passed after correcting one stale owner fixture
(auto-subscription, owner soft-delete, and separate failed-journal DB).
99 distinct scoped Rust cases, no final failures; five repeat cases passed.
Full server/deployed and PostgreSQL acceptance remain separate.
The Pages owner record distinguishes its source/static checks from
passing scoped unit tests (151 Pages + 23 SSR Storefront) and 57 SQLite/SSR
integration cases, including the selected admin locale and Channel identity read cutovers;
The subsequent Channel homepage admin read trio passed another scoped
packet (8 portable + 109 Channel + 153 Pages + 19 GraphQL SQLite) and one
actual `mod-pages` server selection test. The subsequent command cutover
passed 475 Rust unit/SQLite cases and 2 Next caller-journal tests plus scoped
TypeScript checking; the real `mod-pages` host selected/withheld write slot
regression passed (476 Rust + 2 Next, zero failures). On current merged base
`918ce55e27`, the exact Modules grant/Pages builder cutover and independent
host transaction withdrawal passed 940 scoped tests (689 Modules, 157 Pages
unit, 71 targeted Pages SQLite, 22 SSR Storefront, 1 actual host), zero final
failures; 67 Modules tests remain ignored. The first packet exposed 15 stale
Pages test fixtures; both affected targets passed after fixture-only correction.
The later Page Builder health/rollout and scenario evidence contract cut on `8b1b4b49fd` passed 424 scoped backend/SSR and 523 admin cases (947 distinct; 10 portable cases repeated in isolation), with the WASM hydrate check and FBA layout/table guards also passing. One stale baseline journal assertion was corrected to preserve the actual predecessor. Declaration counts are unchanged. PostgreSQL and deployed-profile acceptance remain separate gates.

**Inventory on 2026-12-24, including Commerce, Bundles, Relations and Marketplace Listing → Product cutovers and portable Product schema/Media/Shipping Profile contracts, selected native UI Product readers and Product Taxonomy / Category Image, selected Product command/schema/Media and checkout public contracts.**
The full inventory counts 70 native owners (including separately maintained
Automation and Workflow), 39 nested ports packages, 89 import pairs targeting
ports and 34 targeting owner roots. The reviewed slice excludes those two
owners: 68 owners, 38 ports packages, 88 public and 33 owner-root import pairs.
Taxonomy now declares its own Flex extension identity through the portable Flex port; no Flex runtime dependency was added.
The four historical Auth/Product/Commerce/Forum → Flex pairs are migration-only
under the [MP-05 consolidation correction](../modules/module-presets-plan.md#mp-05-flex-owner-consolidation-correction-2026-12-08).
Thus 29 other owner-root pairs remain for serving/composition/schema classification;
the Order → Flex runtime declaration was removed; no independently installable schema
package is claimed. The strict layout lint recognizes only these named historical
DDL references, with default features disabled and no serving feature escalation.
Auth/User, Forum and Order now use the published selected localized-value storage contract for ordinary and admitted administrative operations. Forum retains only the named historical schema DDL prerequisite.
CodeGraph callers were cross-checked against current source and locked feature
graphs. The seven xtask layout tests and three Flex cache-generation source
guards pass; all 38 reviewed package lints were rerun (31 pass, seven first
blockers), with Auth now reporting its SeaORM port adapter and Product its
standalone Events runtime. Both Flex contract source verifiers and the
architecture/table guards pass. This is a tooling and classification checkpoint,
not a new domain runtime or database verification; the numbered migrations and
DDL are unchanged. The additional Taxonomy–Flex source guard reports the existing
category-delete cleanup call-shape mismatch on unchanged Taxonomy code; inspect
that owner and its guard in the mandatory second CodeGraph pass.
Tenant publishes its existing admission and locale-policy contracts in portable
ports; Commerce no longer imports Tenant runtime. Legacy Shop routing selects
the already-published module-control-plane settings reader.
Commerce removes the Pricing and Channel owner roots, keeping their existing
public contracts. Detached schemas select Pricing read/write independently.
Product catalog commands, schema, list/read/detail and HTTP use explicitly
selected portable capabilities in detached and mounted Commerce. Composition
roots select Product's native Pricing participant; Commerce no longer constructs
a detached Product owner. Journaled checkout retains Product and Inventory availability ports, and
receives its separate selected Inventory reservation identity port explicitly. The native Inventory compensation/return/shipment references now receive the
host-selected Product transaction contract through Inventory; Commerce no longer
imports Product runtime in normal/build profiles. The owner remains a dev fixture.
Commerce now imports Region ports instead of the Region runtime and removes its
already-published Tax runtime dependency. Both owner runtimes remain test fixtures.
Pricing removes its final service-only Channel owner-root import; the existing
public Channel contract remains, and the co-located native reader is explicitly
selected at the standalone read-only composition root.
The merged main adds Auth ports and Channel → Auth/Events. Commerce → Bundles and Commerce → Brand each replace one runtime import with a public import.
Merged main added SEO → Cache and Security → Cache; this cutover removes
Pricing → Product from normal/build imports; Product → Brand adds one pure public contract import. Bundles, Relations and Marketplace Listing replace three Product runtime import pairs with public contract pairs. Commerce uses Product ports for catalog/schema/Media and selected Inventory transaction proofs; the Product owner root is dev-only. Cart Storefront, Pricing Admin, Pricing Storefront and Order Storefront no longer directly import Product runtime in normal/build profiles. Cart Storefront also uses Inventory ports. Commerce also declares Pricing ports, Cart/Product/Pricing Storefront remove direct Pricing runtime imports, and Product Relations replaces its final foreign-runtime import (Pricing) with published ports. These UI package changes do not change native domain-owner totals. These are declarations. Review features and actual calls before classifying
a root import as implementation coupling. The original baseline at
`d122cbaf6b` had 69 owners, 21 nested ports, 44 ports imports and 76 root
imports. Inventory membership does not select a deployment.

At the preceding donor-administration checkpoint, Order and Forum imported
the same portable Flex attached-value storage port for their host-admin native transactions. Exact locale and bounded batch reads
and replacement/cleanup return scope proofs independently checked by the
consumer. Existing pure payload logic remains in Core, donor admission and
locking in Order/Forum, and localized SQL in Flex. The serving host selects and
passes the native participant through GraphQL; no local serving fallback.
That added two public import pairs; ordinary Order and Forum serving
runtime imports remained at that point. The subsequent Order cutover removes
its normal/build Flex runtime dependency. The subsequent Forum cutover also
replaces serving operations, retaining only its historical schema DDL.
Scoped runtime evidence: 509 successful Rust tests (103 Flex, one portable
contract, 351 Forum, two Forum tombstone fixtures, 21 Order unit, 29 Order
service and two real PostgreSQL cases). The PostgreSQL Order case rolls both
donor metadata and localized values back on a substituted proof. Native
storage preserves tenant/donor/locale isolation, rejects duplicate exact leaves
and non-object replacements, and verifies transactional delete/rollback.
Both Forum tombstone fixtures initially lacked the canonical Flex generation
singleton before their historical migrations; fixing the fixture prerequisite
made both pass, including new refusal of deleted-topic reads. No production
migration DDL changed. Static Flex multilingual/standalone, bounded Forum read
model, two owner surface regressions, portable dependency graph and Cargo
table/architecture guards pass. All 38 reviewed strict layouts were rerun. Locked server library check for the
explicit `mod-order,mod-forum,mod-flex` profile (no default opt-ins) passed
(9m38s). No full workspace or unrelated Automation/Workflow suite was run.

Order ordinary localized reads and writes now use the same selected native
Flex participant: creation prepares and writes data in the donor transaction,
reads are transaction-snapshot scoped, and responses to mutations are built
before commit. Commerce's mounted Order read/admin/post-order, staged checkout
creation, confirmation, recovery, settlement and compensation, and Marketplace
paid-event processing receive the host-selected native binding. The checked
Order normal/build graph contains Flex ports but not Flex runtime. The explicit
server profile `commerce-marketplace-financial,mod-flex` and Commerce Admin
native SSR compiled together (no default opt-ins). Verification: 504 successful regular Rust tests and one real
PostgreSQL 16.13 donor test, including missing provider, forged proof rollback,
localized creation/read/list, checkout recovery, and cancellation. All 43
Commerce checkout/cancellation integration tests passed. The known Commerce
module metadata test still expects Customer in the manifest dependency list;
the unchanged assertion remains outside this migration. The scoped source
guards, architecture/table checks and all 38 reviewed layouts were rerun.
This is not a claim of remote or independent deployment support.

The profile-aware strict layout inventory passes for 33 of 38 packages in
the reviewed slice; five have a first blocker. Order is the 33rd passing owner. Auth was the 32nd passing owner.
Auth now publishes storage-neutral OAuth identity/directory and generic native
transaction contracts; the Auth owner supplies the selected implementations and
Channel verifies exact scope and parent proofs before writing. Host REST, native
SSR and middleware select the same reader. Raw domain-owner counts are unchanged.
Auth/Channel scoped verification: 390 successful Rust cases (258 Auth, one
portable-port case, 107 Channel, 20 SQLite lifecycle cases and four actual
PostgreSQL lifecycle cases). The selected provider absence/substitution and
ordered parent-pin rollback are covered; 56 source mutation cases, i18n/DB
multilingual, runtime context, dependency/table guards and exact Cargo graphs
passed. Auth's unrelated JWT cluster drain test failed on unchanged code and
failed in isolation: it invokes cluster `publish` without the lease deadline
which `publish_inner` now requires. Reconcile the test with the granted
publication contract separately; do not weaken JWT admission. Fourteen older
ignored Auth tests were not executed. Locked server core-profile and native Channel SSR library
compilation passed together (14m19s, no default opt-ins). The mounted middleware
regression was authored for the missing and forged reader; the server test
binary and full default-profile check were not run in this slice. The full inventory includes 31 owners without a nested package.
A missing package can be appropriate when no actual external consumer exists;
classify its operations before adding one. Cart, Blog, Profiles, Inventory and Pricing have zero
direct foreign owner-runtime imports. A layout pass is NOT completion of all
consumer operations, remote transports, independent packaging or cluster testing.

Review every actual cross-owner operation, including Core services,
optional modules, event-only integrations and consumers without published
operations of their own. Keep private helpers and storage with their owner.
Publish an operation when there is a consumer. Use the existing
[Distribution queue](../modules/module-presets-plan.md#89-distribution-owner-port-migration)
for sequencing and binding results. This table locates work across owners.
It does not change delivery order, module selection or FBA readiness.

| Scope | Owners | With nested `ports/` | Package requirements | Imports of other owners' `ports/` | Imports of other owner roots |
| --- | ---: | ---: | ---: | ---: | ---: |
| Stock Core | 14 | 12 | 0 | 5 | 1 |
| Stock Optional | 47 | 29 | 43 | 85 | 3 |
| Additional profile owners | 9 | 7 | 17 | 13 | 0 |
| Outside reviewed profiles | 1 | 0 | 2 | 1 | 0 |
| **Total** | **71** | **48** | **62** | **104** | **4** |

**2027-01-01 — remaining root classification.** All four direct owner-root
pairs are the historical Auth, Commerce, Forum and Product migration links
to Flex, namely the original shared generation-trigger DDL. The accepted
[MP-05 correction](../modules/module-presets-plan.md#mp-05-flex-owner-consolidation-correction-2026-12-08)
explicitly keeps that schema in the single Flex package with serving features
disabled. No independent schema package or duplicate DDL is justified to
reduce this count. The four pairs remain counted transparently; zero direct
foreign service-runtime root pairs remain. Operation/selection and behavioral
acceptance are still separate. The next implemented binding is
[Product's selected attached-schema reader](../../crates/modules/flex/docs/implementation-plan.md#selected-product-attached-schema-composition-2027-01-01):
HTTP and event bootstrap share the exact capability, contextual storefront
detail no longer bypasses it, and explicit withdrawal fails closed. 339 initial
portable/Product unit tests plus one final SQLite catalog regression passed
(three ignored), 31 source fixtures and the real Product/Flex server profile
compile passed. The unrelated wider Comments integration target needs its
own feature; no live PostgreSQL, remote or whole-profile acceptance claimed.

Jump to [Core](#stock-core), [Optional](#stock-optional),
[Digital Case](#digital-case), [Marketplace](#marketplace),
[unselected packages](#outside-reviewed-profiles), [layout checks](#contract-package-layout-checks)
or [progress measures](#how-to-measure-progress).

**Reading a row.** The module links to its implementation plan. A
`ports` link opens its own nested contract package manifest. The
example links to a source declaration or owner documentation. It can be
a provider, consumer adapter or candidate for publication. Check its
audience and actual caller before promising support. The last column is
work to verify. For example, a Search source declaration still needs
registration, delivery and authorized serving evidence.

- **Requires** lists the package's `[dependencies]` in `rustok-module.toml`.
  Check the selected composition separately. For example,
  [DigiSeller](../../crates/modules/rustok-digiseller-connector/rustok-module.toml)
  requires Digital Keys at package level.
- **Imports** lists foreign owners by slug. **P** means a dependency on
  their nested ports package. **R** means a dependency on their root
  package. A dash means no declaration in that column. Injected ports,
  shared libraries, callbacks, Events, SQL and host bindings can still
  connect those owners. Trace them through the consumer.
- **Layout** is the current strict `xtask module lint <slug> --fba` result.
  `Pass` checks structural package boundaries; `Blocked` has a first finding
  listed below; `No package` requires operation review, not an automatic bug.
  Inspect each binding separately from its package layout.
- **Review status** describes the example or pending check. *Review* has
  a source reference and needs a consumer trace here. *Queued* points to
  [open binding work](../modules/module-presets-plan.md#migration-queue).
  *Pilot* and *Native tests* link to historical results for that scope.
  *Empty source* flags a registered Search adapter returning no documents.
  *Unselected* requires a profile decision. See the owner plans and
  [readiness board](../modules/registry.md#ffafba-readiness-board-module-owned-ui)
  for existing results beyond these examples. No row certifies a whole module.

**Coverage beyond direct dependencies.** P and R count declarations, including
optional features. Trace injected providers and shared contracts even
when the imports cell is empty. For example, 33 owner roots declare
[Events](../../crates/libs/rustok-events/README.md), 17 declare
[Translation targets](../../crates/libs/rustok-translation-targets/README.md)
and 6 declare [SEO targets](../../crates/libs/rustok-seo-targets/README.md).
These sets overlap. Follow registration through Distribution, the host
or worker, and the actual consumer. Record missing or unused bindings.

**Search publication.** Seven stock modules and the unselected
[Security source](../../crates/modules/rustok-security/src/integrations/mod.rs)
share the [empty lookup pattern](../standards/logic-hygiene-patterns.md#p-rust-empty-lookup-contract--distinguish-an-empty-provider-from-an-implemented-lookup).
For example, Billing [registers a factory](../../crates/modules/rustok-billing/src/module.rs)
but its [source](../../crates/modules/rustok-billing/src/integrations/mod.rs)
returns empty results and its [event descriptors](../../crates/modules/rustok-billing/src/events/mod.rs)
await publication. Identify the consumer, permitted fields and audience
first. If discovery is required, prove a nonempty authorized result, a
denied result, transactional change delivery, removal and rebuild. If it
is intentionally unavailable, record that decision and verify that the
capability is excluded from discovery claims.

**Index comparisons.** The [stock predicate](../../crates/modules/rustok-distribution/src/inventory_index/query_admission.rs)
and [base-price predicate](../../crates/modules/rustok-distribution/src/pricing_index/query_admission.rs)
check materialized rows against live owners in a shared PostgreSQL snapshot.
They support comparison only. A serving query still has to establish
complete Product membership, visibility, channel and scope before filtering,
counting and paging. Include a missing eligible row in the comparison.

#### Stock Core

| Module and plan | Example boundary | Requires | Imports | Layout | Review status | Next check |
| --- | --- | --- | --- | --- | --- | --- |
| [`modules`](../../crates/modules/rustok-modules/docs/implementation-plan.md) [ports](../../crates/modules/rustok-modules/ports/Cargo.toml) | [`lock_enabled_static_module_in_transaction`](../../crates/modules/rustok-modules/src/policy_revision_consumer.rs) | — | — | Pass | Partial | [Native Events writer](../../crates/modules/rustok-events-module/docs/implementation-plan.md#native-database-publisher-contract-separation-2026-12-25) removes the Events module runtime; Iggy-enabled Modules library compiled. Race scheduled publication with Blog disable in the write transaction. [Portable artifact declarations](../../crates/modules/rustok-modules/docs/implementation-plan.md#portable-artifact-declaration-boundary-2026-12-30) consumed directly by Alloy; staging and build owner authority remain. |
| [`auth`](../../crates/modules/rustok-auth/docs/implementation-plan.md) [ports](../../crates/modules/rustok-auth/ports/Cargo.toml) | [`lock_active_auth_tenant`](../../crates/modules/rustok-auth/src/tenant_admission.rs) | — | **P** flex / **R** flex | Pass | Partial | Flex is the MP-05 historical migration-only schema prerequisite; Auth publishes clean selected OAuth directory, identity and transaction reference ports. Race scheduled Blog publication with tenant deactivation. Verify refusal commits no post. [Flex CodeGraph inventory](../../crates/modules/flex/docs/implementation-plan.md#cross-owner-flex-inventory--2026-12-24-codegraph-investigation): User localized reads, writes and explicit cleanup now use the selected Auth/Flex native participant. Ordinary Auth writes prepare fields in the admitted transaction; GraphQL reads a consistent owner snapshot. Selected schema-definition authority and broader lifecycle verification remain open. |
| [`backup`](../../crates/modules/rustok-backup/docs/implementation-plan.md) [ports](../../crates/modules/rustok-backup/ports/Cargo.toml) | [`BackupReadPort`](../../crates/modules/rustok-backup/ports/src/lib.rs) | — | — | Pass | Partial | Mandatory Core Backup and independent control-schema health are registered; host-authorized bounded operator overview uses the portable installation-wide read contract. Existing Core and roundtrip evidence is in the owner plan; verify connected host/operator access and remaining capture/restore serving authority separately. |
| [`cache`](../../crates/modules/rustok-cache/docs/implementation-plan.md) [ports](../../crates/modules/rustok-cache/ports/Cargo.toml) | [`CacheBackend`](../../crates/modules/rustok-cache/ports/src/lib.rs) | — | — | Pass | Review | [Selected native local capabilities](../../crates/modules/rustok-cache/docs/implementation-plan.md#selected-native-local-capabilities-2026-12-25) separate bounded value cache and non-evictable admission; SEO/Security no longer link the Cache root. Verify tenant isolation and refusal of unsupported atomic operations independently. |
| [`channel`](../../crates/modules/rustok-channel/docs/implementation-plan.md) [ports](../../crates/modules/rustok-channel/ports/Cargo.toml) | [`SALES_CHANNEL_ROW_SELECT`](../../crates/modules/rustok-channel/ports/src/postgres_projection.rs) | — | **P** auth | Pass | Partial | Channel now selects the clean Auth read/reference contracts; the cutover removes the Events runtime import in favor of the accepted shared receipt primitive; [receipt fence and replay regression](../../crates/modules/rustok-channel/docs/implementation-plan.md#public-translation-receipt-boundary-pass-1) passed SQLite, source guard and refreshed CodeGraph; default/service direct dependency trees verify the cutover; the [generic native contract cutover](../../crates/modules/rustok-channel/docs/implementation-plan.md#portable-native-channel-contracts-pass-1) removes ORM from the ports package and strict layout now passes; 5 portable, 108 owner, 20 SQLite and 42 reference guard cases passed; refreshed CodeGraph callers and source re-trace confirmed nine concrete generic implementations despite the graph implementation-query blind spot; selected server host `mod-blog,mod-pricing` check passed (fourteen pre-existing Flex warnings); isolated PostgreSQL 16.13 translation replay and native identity pin 2/2 passed; the owner-selected active identity implementation is shared by native host and standalone Pricing, including the existing guarded native relation. Compare Index scan and exact reload under the same tenant and channel revision. The former revisioned Channel locale policy consumed Tenant public locale authority; native policy ownership is now independent, while host pre-admission and Tenant authoring projections remain cutover gaps. [Accepted replacement ADR](../../DECISIONS/2027-01-01-channel-owned-language-policy.md) and [historical owner evidence](../../crates/modules/rustok-channel/docs/implementation-plan.md#channel-language-policy-gap). [Homepage operator read projections](../../crates/modules/rustok-channel/docs/implementation-plan.md#homepage-operator-public-read-projections-pass-1): portable bounded directory, assignment and Web-routing workspace, selected and independently validated; 8 portable + 109 owner + 153 Pages + 19 GraphQL SQLite tests passed for the complete read trio; locked server `mod-pages` selected/withheld binding test also passed (290 tests total). [Homepage command receipt boundary](../../crates/modules/rustok-channel/docs/implementation-plan.md#homepage-operator-durable-command-boundary-pass-1) passed 476 Rust + 2 Next tests, including actual selected/withheld write host, CAS, known rollback and replay; Pages root Channel import is now dev-only. The native language-policy owner no longer consumes even the neutral Tenant-backed `LocalePolicyPort`; no Tenant package edge is introduced. The FBA edge inventory remains unchanged. [Homepage language admission](../../crates/modules/rustok-pages/docs/implementation-plan.md#channel-owned-homepage-language-admission-2027-01-01): native profile CAS verifies the exact policy revision and directory for fresh commands, preserves exact replay; 113 native and eight portable tests passed. |
| [`email`](../../crates/modules/rustok-email/docs/implementation-plan.md) [ports](../../crates/modules/rustok-email/ports/Cargo.toml) | [`EmailDeliveryPort`](../../crates/modules/rustok-email/ports/src/lib.rs) | — | — | Pass | Review | Trace a Forms delivery and reconcile an uncertain send before retry. |
| [`index`](../../crates/modules/rustok-index/docs/implementation-plan.md) [ports](../../crates/modules/rustok-index/ports/Cargo.toml) | [`IndexSource`](../../crates/modules/rustok-index/ports/src/source.rs) | — | — | Pass | [Native tests](../../crates/modules/rustok-index/docs/implementation-plan.md#public-index-and-query-graph-contracts) | Verify Query Graph admission and live visibility with an independent supplier under M9.6. |
| [`search`](../../crates/modules/rustok-search/docs/implementation-plan.md) [ports](../../crates/modules/rustok-search/ports/Cargo.toml) | [`SearchProjectionSource`](../../crates/modules/rustok-search/embedded/src/lib.rs) | — | **P** channel | Pass | Partial | [Projection page admission](../../crates/modules/rustok-search/docs/implementation-plan.md#projection-page-admission-pass-1): trace ingestion and reconciliation; portable 3/3, driver 2/2 and real isolated PostgreSQL 16.13 cycle-rejection/scope-preservation 1/1 passed; strict scoped gates and CodeGraph actual driver validators verified. [Native registration split](../../crates/modules/rustok-search/docs/implementation-plan.md#separate-portable-and-native-search-registration-pass-2) makes all-feature portable graph storage-free and rejects mismatched built source identities. Strict layout, 26 targeted Rust cases including native identity guard, 17 source mutations and selected server/distribution compilation, isolated Docs, native all-targets Clippy and 13 scaffold tests pass. Legacy snapshot fallback and whole-rebuild deadline remain open. Verify storefront audience before results, counts and suggestions. |
| [`outbox`](../../crates/modules/rustok-outbox/docs/implementation-plan.md) [ports](../../crates/modules/rustok-outbox/ports/Cargo.toml) | [`OutboxRelayPort`](../../crates/modules/rustok-outbox/ports/src/lib.rs) | — | — | Pass | Partial | [Selected relay runtime](../../crates/modules/rustok-outbox/docs/implementation-plan.md#selected-relay-runtime-contract-2027-01-01): bounded pass request/result, platform policy, startup preflight and metrics. [Selected retention](../../crates/modules/rustok-outbox/docs/implementation-plan.md#selected-retention-contract-2027-01-01): exact policy-bound sweep, portable bounds and result validation. [Selected relay admission](../../crates/modules/rustok-outbox/docs/implementation-plan.md#selected-relay-execution-admission-2027-01-01) binds portable policy and exact transaction-local evidence; native SQL claims, deletion and route checkpoints remain owner authority. [Selected local route and shared drain](../../crates/modules/rustok-outbox/docs/implementation-plan.md#selected-local-route-and-shared-drain-2027-01-01) moves local relay/retention selection into the portable factory and cutover drain into the canonical shared storage contract; 250 scoped Rust cases (ten ignored), strict FBA and source gates pass. [Selected historical broker drain](../../crates/modules/rustok-outbox/docs/implementation-plan.md#selected-historical-broker-drain-2027-01-01): exact source/target, group/topic/event scope, cooperative cursors and one selected factory; 195 scoped Rust cases (eight ignored), strict FBA, source gates and server/standalone compilation passed. Verify interrupted relay and duplicate delivery by event identity. |
| [`events`](../../crates/modules/rustok-events-module/docs/implementation-plan.md) | [`DatabaseEventWriter`](../../crates/modules/rustok-events-module/embedded/src/publisher.rs) | — | **P** iggy_connector, outbox | No package | Partial | [Selected Outbox worker](../../crates/modules/rustok-events-module/docs/implementation-plan.md#selected-outbox-relay-runtime-2027-01-01): supervision uses the portable selected handle, without native relay construction. [Selected retention](../../crates/modules/rustok-events-module/docs/implementation-plan.md#selected-outbox-retention-2027-01-01) uses the portable selected handle and exact policy. [Selected relay admission](../../crates/modules/rustok-events-module/docs/implementation-plan.md#selected-relay-policy-admission-2027-01-01) preserves startup and both reverse-transition transaction fences. [Selected local route and shared drain](../../crates/modules/rustok-events-module/docs/implementation-plan.md#selected-local-route-and-shared-drain-2027-01-01): no native local relay/retention construction; borrowed resume owns queue and historic-route fences. Withdrawal and substituted route refuse graph publication. [Selected historical broker drain](../../crates/modules/rustok-events-module/docs/implementation-plan.md#selected-historical-broker-drain-2027-01-01): historical broker-only route and cursor lifecycle are selected public contracts, substituted cursor closes and refuses. [Selected DLQ administration and Outbox root removal](../../crates/modules/rustok-events-module/docs/implementation-plan.md#selected-dlq-administration-and-outbox-root-removal-2027-01-01): exact tenant/filter page and credential/receipt-bound command; Events normal/build no longer links Outbox native; 196 scoped Rust cases (eight ignored), strict FBA and standalone/server compilation passed. [Selected Iggy settings](../../crates/modules/rustok-events-module/docs/implementation-plan.md#selected-iggy-connector-settings-2027-01-01): connector-owned singleton read/write and probe selected through portable ports; 163 Rust cases (four ignored), FBA, SSR and server compilation passed; poison receipt and reconciliation still import connector root at that checkpoint. [Selected neutral poison runtime](../../crates/modules/rustok-events-module/docs/implementation-plan.md#selected-neutral-poison-receipt-runtime-2027-01-01): host-selected receipt port, exact lookup/claim proof and first retained diagnostics; 183 scoped Rust cases (four ignored), strict FBA, dedicated source guards and the real server/affected PostgreSQL-Iggy fixture compilation passed; offline reconciliation, owner-specific fence and inspection remain native. [Selected inspection and owner claim guard](../../crates/modules/rustok-events-module/docs/implementation-plan.md#selected-poison-inspection-and-owner-claim-guard-2027-01-01): count-only selected observer and exact borrowed owner admission; 186 scoped Rust cases (four ignored), dedicated source guards, strict FBA, server and affected PostgreSQL fixture compilation passed; native offline/reverse fence remained at that checkpoint. [Selected global reconciliation and reverse source fence](../../crates/modules/rustok-events-module/docs/implementation-plan.md#selected-global-reconciliation-and-reverse-source-fence-2027-01-01): all four global offline paths consume exact selected phase/tail/group proof on the borrowed transaction; reverse physical fence selected by the host; 188 scoped Rust cases (four ignored), strict FBA, dedicated source guards, server and affected PostgreSQL/Iggy fixture compilation passed. Social Graph per-group offline receipt checks remained at that checkpoint. [Selected per-group reconciliation and Iggy Connector root removal](../../crates/modules/rustok-events-module/docs/implementation-plan.md#selected-per-group-reconciliation-and-iggy-connector-root-removal-2027-01-01): defining exact group verification on the borrowed transaction, host-selected native implementation, both Events normal/build owner declarations removed (dev-only fixtures); 189 scoped Rust cases (four ignored), dedicated guards, strict FBA, actual server, affected PostgreSQL/Iggy fixtures and relocated host CLI compilation passed. Counts: 71 / 48 / 102 / 4; four remaining root pairs are historical Flex DDL. Test committed delivery in both profiles including restart. |
| [`iggy_connector`](../../crates/modules/rustok-iggy-connector/docs/implementation-plan.md) [ports](../../crates/modules/rustok-iggy-connector/ports/Cargo.toml) | [`IggyConnectorSettingsPort`](../../crates/modules/rustok-iggy-connector/ports/src/settings.rs) | — | — | Pass | Partial | [Selected singleton settings](../../crates/modules/rustok-iggy-connector/docs/implementation-plan.md#selected-iggy-connector-settings-2027-01-01): portable DTOs and selected read/write, exact secret owner and native probe cleanup. [Selected neutral poison receipt runtime](../../crates/modules/rustok-iggy-connector/docs/implementation-plan.md#selected-neutral-poison-receipt-runtime-2027-01-01) defines portable identity, claim and lookup; exact publisher evidence is verified inside the original SQL transaction. [Selected inspection and owner claim guard](../../crates/modules/rustok-iggy-connector/docs/implementation-plan.md#selected-poison-inspection-and-owner-claim-guard-2027-01-01): group-bound count-only read and exact guard admission on the borrowed transaction. [Selected global reconciliation and reverse source fence](../../crates/modules/rustok-iggy-connector/docs/implementation-plan.md#selected-global-reconciliation-and-reverse-source-fence-2027-01-01): exact phase/tails/group and physical-coordinate proofs; complete visibility/terminal checks in both global phases. [Selected per-group receipt checks and Events root removal](../../crates/modules/rustok-iggy-connector/docs/implementation-plan.md#selected-per-group-receipt-checks-and-events-root-removal-2027-01-01): exact group history/pending/lock/tails selected through portable binding. Broker custody and deployment evidence remain separate. Reject acknowledgement outside its stream, topic or partition. |
| [`tenant`](../../crates/modules/rustok-tenant/docs/implementation-plan.md) [ports](../../crates/modules/rustok-tenant/ports/Cargo.toml) | [`TenantStorefrontReadBinding`](../../crates/modules/rustok-tenant/ports/src/lib.rs) | — | — | Pass | Partial | Portable admission and locale-policy contract; strict layout passes. Commerce consumes the selected pair, validates exact tenant and revisioned locale policy and bounds both waits. Strict FBA and 54 Tenant owner tests passed; scoped selected Commerce and PostgreSQL evidence recorded. Standalone language transaction and former storefront-language adapter removed after last runtime consumers migrated; remaining Tenant owner read/CAS unchanged. |
| [`rbac`](../../crates/modules/rustok-rbac/docs/implementation-plan.md) [ports](../../crates/modules/rustok-rbac/ports/Cargo.toml) | [`PersistedUserAuthorityReader`](../../crates/libs/rustok-api/src/tenant_rbac.rs) | — | — | Pass | Queued | Revoke a grant between AI admission and persistence. Verify zero owner writes. |
| [`translation`](../../crates/modules/rustok-translation/docs/implementation-plan.md) | [`MachineTranslationPort`](../../crates/modules/rustok-translation/src/machine.rs) | — | — | No package | Partial | [Selected Tenant locale contract](../../crates/modules/rustok-translation/docs/implementation-plan.md#selected-tenant-locale-contract-cutover-pass-1-2026-12-25): both transports require the host binding; locked Cargo trees, two GraphQL regressions, one native Admin SSR regression, Tenant FBA and refreshed graph pass; unrelated admin UI/public-error source guards remain open. Disable the machine provider and preserve human translations and owner approval separately. Current locale policy is the neutral API contract, not a Tenant ports declaration. |

#### Stock Optional

| Module and plan | Example boundary | Requires | Imports | Layout | Review status | Next check |
| --- | --- | --- | --- | --- | --- | --- |
| [`accounting`](../../crates/modules/rustok-accounting/docs/implementation-plan.md) [ports](../../crates/modules/rustok-accounting/ports/Cargo.toml) | [`AccountingDocumentPostingPort`](../../crates/modules/rustok-accounting/ports/src/lib.rs), [`AccountingDocumentAnnotationsPort`](../../crates/modules/rustok-accounting/ports/src/annotations.rs) | — | **P** flex | Pass | [Pilot](#first-command-through-the-selected-provider) | Pilot covers posting and repeat delivery. Check journal disclosure separately.  Published raw journal/read/storno and exact evidence validation alongside the existing document-posting contract; Balance consumes the selected portable pair. [Flex CodeGraph inventory](../../crates/modules/flex/docs/implementation-plan.md#cross-owner-flex-inventory--2026-12-24-codegraph-investigation): document annotations and editor attribution now use one selected Accounting owner port, which consumes the selected generic Flex schema port in the same transaction; no journal-owned storage moved. Exact tenant/locale/actor evidence and rollback preserve the posted facts. |
| [`ai`](../../crates/modules/rustok-ai/docs/implementation-plan.md) | [`AiOrderStatusReader`](../../crates/modules/rustok-ai/src/ports/order_status_reader.rs) | — | **P** alloy | No package | Partial | [Selected Alloy script assistance](../../crates/modules/rustok-ai/docs/implementation-plan.md#selected-alloy-script-assistance-contract-2027-01-01): list/get/validate/run through one owner-selected port; no native Alloy graph in AI's locked server profile, including MCP's remote-only adapter. 149 scoped Rust cases (one ignored), four source guards, strict Alloy FBA, locked table and production mod-ai/mod-alloy compilation passed; no live deployed/PostgreSQL acceptance. Check effective order_status intent and current grants before enrichment. |
| [`alloy`](../../crates/modules/alloy/docs/implementation-plan.md) [ports](../../crates/modules/alloy/ports/Cargo.toml) | [`AlloyScriptAssistPort`](../../crates/modules/alloy/ports/src/lib.rs), [`AlloyPublishedRhaiSourceProvider`](../../crates/modules/alloy/src/runner/import.rs) | — | **P** modules | Pass | Partial | [Portable artifact declaration cut](../../crates/modules/alloy/docs/implementation-plan.md#modules-artifact-declaration-public-contract-2026-12-30); selected [staging port cut](../../crates/modules/alloy/docs/implementation-plan.md#selected-modules-staging-port-2026-12-31) uses one public owner trait and validates exact receipt identity. The [authoring build submission port](../../crates/modules/alloy/docs/implementation-plan.md#selected-modules-authoring-build-submission-2026-12-31) now checks exact deterministic receipt and source CAS identity; [Completed-build public cut](../../crates/modules/alloy/docs/implementation-plan.md#modules-completed-build-public-contract-and-root-removal-2026-12-31) removes the owner root, including its transitive template dependency; [Installed-parent policy public contract](../../crates/modules/alloy/docs/implementation-plan.md#installed-parent-policy-public-contract-2026-12-31) binds the exact effective installation and policy observation; audit evidence comes from the same prepared sandbox request (200 scoped Rust cases, two ignored; strict Modules FBA, locked table, two source guards and production mod-alloy passed; no deployed or PostgreSQL acceptance). Earlier build cut: 206 scoped Rust cases including 23 native build tests (five ignored), strict Modules FBA, locked table, six source guards and production server mod-alloy, CLI, build-worker, registry/verification adapters and registry-pull-worker binary compilation passed. Remaining qualification: live deployed runtime/revocation fencing; AI consumes the owner-selected portable script assistance port; next native infrastructure cuts: Events → Outbox/Iggy. |
| [`automation`](../../crates/modules/rustok-automation/docs/implementation-plan.md) | [Webhook admission](../../crates/modules/rustok-automation/src/webhook.rs) | workflow | **P** workflow, tenant | No package | Partial | [Portable selected Tenant read factory](../../crates/modules/rustok-automation/docs/implementation-plan.md#tenant-read-factory-contract-cutover-pass-1) removes Automation’s direct Tenant runtime import; refreshed graph, locked dependency tree, six webhook regressions, one owner registration test and Automation strict gate verified; Tenant library Clippy passed, unrelated all-targets warning remains. Check scenario submission, denial and retry after withdrawal. |
| [`billing`](../../crates/modules/rustok-billing/docs/implementation-plan.md) | [`BillingSearchProjectionSource`](../../crates/modules/rustok-billing/src/integrations/mod.rs) | — | **P** search | No package | Empty source | Decide whether billing documents may enter public Search. Verify the approved scope or exclusion. |
| [`blog`](../../crates/modules/rustok-blog/docs/implementation-plan.md) [ports](../../crates/modules/rustok-blog/ports/Cargo.toml) | [`BlogEditorialDraftPort`](../../crates/modules/rustok-blog/ports/src/editorial_draft.rs) | channel, content, events, taxonomy | **P** channel, comments, newsletter, profiles, reactions, search | Pass | Native tests | Zero direct foreign runtime imports; Channel/Comments/Content/Profiles/Reactions selected contracts and Blog CLI/SSR verified. See owner plan; independent deployment remains open. [Flex CodeGraph inventory](../../crates/modules/flex/docs/implementation-plan.md#cross-owner-flex-inventory--2026-12-24-codegraph-investigation): Category delete indirectly invokes selected capability cleanup through Taxonomy; no new Blog→Flex runtime import. [Channel-owned SEO route languages](../../crates/modules/rustok-blog/docs/implementation-plan.md#channel-owned-seo-public-route-language-selection-2027-01-01): exact language selection, active ID/slug and publication version fence; 244 Blog tests passed after correcting a stale cross-project fixture. |
| [`brand`](../../crates/modules/rustok-brand/docs/implementation-plan.md) [ports](../../crates/modules/rustok-brand/ports/Cargo.toml) | [`BrandReferenceReadPort`](../../crates/modules/rustok-brand/ports/src/lib.rs) | product | **P** media | Pass | Partial | Native Product assignment uses a selected transaction-bound active Brand owner proof; no Brand runtime dependency in Product production. Native sealed lifecycle publication/required BrandDeleted delivery and Product cleanup are implemented; Selected seven catalog reads and three receipt-bound commands are now published in Brand ports, including canonical DTO and logo validation. Native owner receipt and outbox transaction verified on SQLite and PostgreSQL; legacy invalid link remediation and remote lifecycle verification remain separate. |
| [`calendar`](../../crates/modules/rustok-calendar/docs/implementation-plan.md) | [`CalendarSearchProjectionSource`](../../crates/modules/rustok-calendar/src/integrations/mod.rs) | — | **P** search | No package | Empty source | Decide whether appointments may enter public Search. Verify the approved scope or exclusion. |
| [`calls`](../../crates/modules/rustok-calls/docs/implementation-plan.md) | [`CallsSearchProjectionSource`](../../crates/modules/rustok-calls/src/integrations/mod.rs) | — | **P** search | No package | Empty source | Decide whether call metadata may enter public Search. Verify the approved scope or exclusion. |
| [`cart`](../../crates/modules/rustok-cart/docs/implementation-plan.md) [ports](../../crates/modules/rustok-cart/ports/Cargo.toml) | [`CartCheckoutIdentityReadPort`](../../crates/modules/rustok-cart/ports/src/lib.rs) | fulfillment, region, tax | **P** channel, fulfillment, region, tax | Pass | Native tests | [Cart owner plan](../../crates/modules/rustok-cart/docs/implementation-plan.md#implementation-plan-for-rustok-cart): Fulfillment, Region and Tax selected public contracts; no other owner in the normal/build graph. 108, 132 and 133 scoped test results; external transport remains separate. Canonical Cart DTO and pricing/context projection definitions are portable; the owner transaction consumes the same selection/normalization logic. Six portable, 35 owner unit and 69 Cart integration cases passed in the 713-test packet. No new owner dependency. Portable pricing observation and existing read/write/promotion contract definitions now share one owner proof; native locked SQL adapter remains. Platform money kernel is a storage-free leaf reexported by Core, with unchanged conversion rules. 719 scoped Rust cases, including five unchanged money and ten portable Cart tests, 42 source/registry fixtures, FBA and production marketplace-financial compilation passed; two skipped. Removed raw checkout/promotion implementations and mutable snapshot executor; guarded binding now refuses begin without the admitted preparation and verifies exact cached Cart tenant/ID. 717 scoped Rust cases, two ignored, 129 source/registry regression fixtures, strict FBA, architecture/remediation and production marketplace-financial check passed. [Cart identity and marketplace read cutover](../../crates/modules/rustok-cart/docs/implementation-plan.md#cart-identity-and-marketplace-snapshot-public-selection): defining marketplace read/command ports and exact scoped response; native admitted binding supplies both readers. Fresh unbound journal fails closed; retained replay is independent. 724 scoped Rust successes (two ignored), including three SQLite migration reconciliation smoke cases; 112 source mutation fixtures, focused guards and marketplace-financial production compilation passed. Host runtime/transaction participant extraction remains; counts unchanged. [Selected native transaction participant](../../crates/modules/rustok-cart/docs/implementation-plan.md#selected-native-cart-checkout-transaction-participant): Cart line proof and settlement borrow the caller transaction via defining ports; exact scope, variant, quantity and lifecycle proof. 725 scoped Rust successes (two ignored), including three SQLite migration reconciliation smoke cases; 112 source mutation fixtures, focused guards and marketplace-financial production compilation passed. Host runtime/atomic handle remain. [Portable atomic checkout admission and handle](../../crates/modules/rustok-cart/docs/implementation-plan.md#portable-atomic-checkout-handle-and-selected-admission): defining pricing callback, opaque bound handle and native host selection; removed unbound factories/service accessors. Exact prepared proof and withdrawal regressions passed, 726 Rust cases (two ignored), including all three actual server Cart/Fulfillment host selection tests; 132 source mutation fixtures and focused guards passed. Marketplace-financial production compilation passed. Remaining Cart host runtime/transport cuts. [Checkout shipping-read carrier cutover](../../crates/modules/rustok-cart/docs/implementation-plan.md#checkout-shipping-read-carrier-cutover): REST, GraphQL, native checkout and planner now consume selected public Fulfillment shipping reads directly; no native Cart carrier in those paths. Explicit withdrawal masks stale selection. Remaining promotion/storefront GraphQL adapters keep Cart root; counts unchanged. 723 scoped Rust cases (two ignored), 158 source-regression fixtures, strict FBA, architecture/remediation and marketplace-financial production check passed. [Selected Cart promotion](../../crates/modules/rustok-cart/docs/implementation-plan.md#selected-cart-promotion-contract-in-graphql-and-admin-ssr): GraphQL and actual SSR consume the same bounded selected public port; preview proves exact request, write validates Cart identity, no hidden native runtime or duplicate SSR implementation. SSR direct Cart dependency removed; Commerce storefront adapter root remains. 732 scoped Rust successes (two ignored), 164 source regressions, FBA/remediation, marketplace-financial production/host target check and hydrate WASM passed. [Commerce native Cart root removed](../../crates/modules/rustok-cart/docs/implementation-plan.md#commerce-native-cart-root-removed): defining portable responses, exact selected scope, no faux Cart crate alias. Explicit storefront withdrawal masks stale selection across GraphQL/HTTP/native. Normal/build Commerce excludes Cart (dev-only); 71 owners / 44 ports / 97 public / 8 owner-root. 727 scoped Rust successes (two ignored), 167 source-regression fixtures, focused guards, FBA/remediation and marketplace-financial server/host-target compile passed. [Selected Cart locale and transaction response](../../crates/modules/rustok-cart/docs/implementation-plan.md#selected-cart-tenant-locale-and-transaction-response-2027-01-01): ordinary and marketplace title writes and context/checkout creation use selected native Tenant authoring admission; readback is materialized before commit. 109 scoped Rust cases and strict guard/table checks passed; production Commerce/Flex server, Cart storefront SSR and affected integration targets compile, adding only the Cart → Tenant portable pair.; Channel locale transaction and checkout price-locale proof replace Tenant ports (521 Rust cases, 50 mutation source tests, selected server/SSR compile; normal/build Cart excludes Tenant). |
| [`comments`](../../crates/modules/rustok-comments/docs/implementation-plan.md) [ports](../../crates/modules/rustok-comments/ports/Cargo.toml) | [`CommentsThreadPort`](../../crates/modules/rustok-comments/ports/src/thread.rs) | — | — | Pass | Native tests | Portable Comments contract and Content/Comment consumer cutover verified in the 700-test scope. Review remaining behavior and external deployment separately. |
| [`commerce`](../../crates/modules/rustok-commerce/docs/implementation-plan.md) | [Checkout orchestration](../../crates/modules/rustok-commerce/docs/README.md) | cart, fulfillment, inventory, order, payment, pricing, product, region | **P** brand, cart, channel, customer, fulfillment, inventory, marketplace, marketplace_allocation, marketplace_balance, marketplace_commission, media, order, payment, pricing, product, product_bundles, product_relations, region, tax / **R** flex | No package | Partial | Flex root is a historical migration-only schema prerequisite under MP-05. Explicit embedded compatibility composition selects owners; Cart paths use selected Fulfillment/Region/Tax bindings. Native server/SSR and targeted Commerce test compilation verified; direct Commerce root imports remain. [Product CodeGraph inventory](../../crates/modules/rustok-product/docs/implementation-plan.md#cross-owner-public-contract-inventory--2026-12-23-codegraph-audit): Product schema read/write DTOs, Media reference/maintenance and Shipping Profile contracts are published in Product ports. Native Product Admin schema reads and writes select the same owner capabilities as mounted Commerce GraphQL; Category Image now selects the public administration port and Taxonomy native collaboration is generically declared in Product ports. Mounted Commerce command/schema/Media and checkout use authoritative optional public bindings; Order Storefront has no direct Product runtime dependency. Commerce mounted read/list/detail, Product structural proof, Cart availability and Pricing read/write now use selected bindings; mounted Product runtime carrier is removed. Pricing read/write DTOs and errors now import the portable Pricing package; detached compatibility and other domain calls remain open. Commerce now selects the public Relations read/write and recommendation provider, with no Relations runtime import even in detached schemas. Commerce now selects portable Bundle reads and receipt-bound commands and no longer imports the Bundle runtime. Commerce selects Brand catalog reads and receipt-bound commands, with canonical Brand DTO/logo validator and explicitly bound detached reference proof; Brand root is dev-only; 25 scoped Rust tests, PostgreSQL 16.13/SQLite receipt and lifecycle evidence, strict FBA and 15 source-guard cases and locked default server/SSR compilation passed. Collection membership SQL is a non-serving comparison. The append-only native membership tenant fence preserves Product and Collection cascades; PostgreSQL 16.13/SQLite SQL backfill, invalid-legacy rollback and downgrade/reapply verified; 4/4 migration-only Rust tests passed. No additional import pair or portable package justified. Region/Tax root imports removed from Commerce normal/build graphs; selected Region read, native Cart transaction policy and Tax now remain authoritative across mounted/detached/native checkout. Native Fulfillment uses the complete selected Cart runtime; journaled checkout retains the caller Region. 635 scoped Rust successes, PostgreSQL rollback/replay and 40 source mutation checks, locked default server/native SSR and two selected provider test targets compile; three unrelated pre-existing broad tests reproduced on prior binaries. Channel root now dev-only; explicit selected active Channel, detached Pricing participants and portable Shop route grammar. 1,275 scoped Rust successes including PostgreSQL checkout rollback/retry; three unchanged prior failures. Locked default server/native SSR compile passed (14m05s). Pricing root now dev-only; detached read/write and Product Pricing lifecycle capability selection is explicit, with no local Pricing factory. 668 scoped Rust successes including isolated PostgreSQL checkout rollback/retry; 69 source regression cases. Three unchanged unrelated broad failures; locked default server/native SSR compile passed (3m45s). Tenant root now dev-only; host-selected tenant/locale pair and control-plane Shop settings reader. 737 scoped Rust successes including isolated PostgreSQL checkout compensation, 85 contract regression cases and strict Tenant layout. Three unchanged prior failures. Locked default server/native SSR and migration smoke target compile passed (17m29s). Catalog phase: explicit host/detached Product read/detail/list/schema/command and HTTP capabilities; portable query and channel-visibility grammar, media presentation and Inventory error policy; journaled checkout retains selected Product/Inventory availability and explicitly receives the distinct reservation identity participant. Native Inventory transaction references are now selected at host composition; the Product root is dev-only. 1,087 scoped Rust successes (including PostgreSQL 16.13 rollback/retry), 117 source cases, pure Product ports graphs and inventory/documentation guards passed. Three previously reproduced unrelated Commerce cases fail unchanged. Locked default server/native SSR check passed (8m52s) for the catalog phase. Transaction phase: normal/build standard and marketplace-financial graphs exclude Product even transitively; 938 scoped Rust successes including four PostgreSQL 16.13 cases, 144 source cases, table/dependency/docs checks passed. Three unchanged pre-existing Commerce failures. Locked default server/native SSR check passed (3m15s). Allocation commands now use the published package and same host-selected financial chain for HTTP and GraphQL; the native composed process lives at the server root. Public Commission assessment validator and exact Allocation-to-Commission correlation prevent substituted seller, order line or amounts before the checkout economics checkpoint.  Marketplace Balance commands use portable contracts and prove exact pre-capture assessment postings before completing the financial journal.  Marketplace root command contract now selected at host; Commerce validates exact reversal evidence before its inbox acknowledges the operation. Current declaration removes the Tenant package requirement and portable import; neutral request/locale context is no longer counted as a foreign owner-pair. Selected Inventory checkout and return-restock ports now bind at host composition; fresh tracked admission precedes return effects, and interrupted completion recovers through the same selected receipt authority. 814 scoped Rust successes, one known unrelated Order state conflict, five ignored; native shipment/cancellation still retain Inventory root.  Shipment now uses a single public native preparation/movement binding; actual borrowed Fulfillment transaction and provenance/Events preserved, withdrawal fails closed. Only Inventory checkout cancellation/compensation root residual remains. 823 scoped Rust successes, 55 source cases, same Order state conflict and five ignored; host authored, not executed.  Cancellation/compensation now consume the host-selected native transaction contract; the Inventory root is dev-only and absent from the normal/build graph. 858 scoped Rust successes, 86 source cases, same previous Order state conflict and five ignored; normal/build standard and marketplace-financial graphs exclude Inventory even transitively.  Fulfillment lifecycle reader now selected by optional public capability across actual transports and related Order/return reads; root remains for other operations. 721 scoped Rust successes, four ignored and the same Order state conflict; source and declaration gates pass.  Shipping-option catalog public read pair and administrative writer are independently selected, no concrete fallback, checked writer portable. Other Fulfillment lifecycle/checkout owner dependencies remain. 745 scoped Rust successes, four ignored, same previous Order conflict; portable/architecture/source checks pass.  Fulfillment lifecycle/create/recovery public defining types and host-selected optional commands; native checkout/provider and explicit fixture composition remain. 741 scoped Rust successes, 59 source mutation cases, four ignored and the same prior Order conflict; selected server production library compilation passed. Checkout execution ensure/adopt and recovery are now portable and host-selected; no implicit staged native fallback, invalid response parks for reconciliation. Legacy one-shot checkout/provider residual remains; 732 scoped Rust successes, 13 source mutation cases, two ignored and same prior Order conflict; selected server production library check passed. Paid-order event and recovery sweep now share selected portable queue/retry authority; native journal admission retained. Legacy native provider paths remain; 718 scoped Rust successes, 48 source mutation cases, two ignored and same prior Order conflict; server production check passed. Embedded return refund now selects the portable lifecycle reader and shares the mounted complete-history validator; missing capability refuses before return creation. Public shipment-item bound and manual provider ID replace root imports. 613 scoped Rust successes, 34 source mutation cases, two ignored, no failures in this packet; superseded one-shot checkout executor and redundant wrapper now removed; production and embedded integration fixtures use the canonical staged pipeline. 97 source mutation cases, 573 scoped Rust successes, all 35 checkout scenarios, two ignored and the prior Order GraphQL conflict; provider/native factory root remains. Duplicate Fulfillment manual/lifecycle facade, provider label wrapper and journaled service removed; actual selected owner commands are the single execution path. Manual create uses exact Order scope and full bounded portable shipment history. 707 scoped Rust successes, 53 source mutation cases, two ignored and same prior Order conflict; then root declaration removed: selected generic native shipment participant is defined in Fulfillment ports, owner private token and transaction retained, factories confined to explicit test fixtures and production host. Both locked production graphs exclude Fulfillment; 59 source mutation cases and 858 scoped Rust successes, five ignored and prior Order GraphQL conflict; production server check passed. Order checkout identity/completion/compensation/settlement contracts and existing selected DTOs now import their defining ports; native creation/recovery and transactional cancellation remain. 472 scoped Rust successes, one ignored, 12 source cases; previous GraphQL conflict not rerun. Selected Order checkout settlement is host-owned, no local writer; obsolete one-shot compensation removed and active compensation guards updated. 602 scoped Rust successes, three ignored, all 92 GraphQL parity cases pass; 12 source mutation cases. Locked production server mod-commerce check passed. Selected read-only checkout Order projection; exact stored checkout identity, no obsolete recovery writer. 606 scoped Rust successes, three ignored, 91 source regressions. Production server mod-commerce compiled. Selected Order pending creation/confirmation with actual identity evidence, canonical hash/response proof and unchanged Inventory adoption sequence. 608 scoped Rust successes, three ignored, 92 source mutation cases; production mod-commerce compiled. Selected paid-label admission batch; exact selected checkout Order identity before first bind and immutable later checkpoint CAS; native existence wrappers removed. 609 scoped Rust successes, three ignored, 100 source cases; production mod-commerce compiled. Selected Order cancellation transaction admission/final transition and generic ordinary/compensation participants; native Order factory now host-only in serving path; 629 scoped Rust successes, six ignored, 100 source cases; production mod-commerce compiled. Marketplace paid-event inbox, worker and operator now reuse selected checkout Order projection with exact bound plan/Cart/Order; native runtime forwarding retired. 514 scoped Rust successes (marketplace-financial), capability guard passed; production marketplace-financial server compiled. Selected post-order only: redundant native executor and entry removed, all exchange receipts bind terms, shipment admission precedes return creation; typed bounded errors. 570 scoped Rust successes, three ignored, 106 source cases and standalone transport guard; production marketplace-financial server compiled. Direct GraphQL Order read: removed shim/task-local/raw error bridge; six shared portable response proofs, explicit selection/withdrawal, no resolver native read factory; 605 scoped Rust successes, four ignored, 106 source cases; production marketplace-financial server compiled. Selected Order admin/post-order command carriers now live in the defining public ports package; host-only native factory, explicit optional withdrawal, no detached Order reconstruction. Commerce backend Order root is dev-only (locked normal/build graph, including marketplace-financial); 616 distinct scoped Rust successes, four ignored, 106 source mutations, nine direct guards, final 553 Commerce repeats and targeted withdrawal regression passed. Production marketplace-financial server library compiled. Commerce Leptos SSR now also uses selected public reads/commands and the same Commerce apply/refund orchestration as GraphQL/REST; native Order dev-only in SSR as well, shared receipt identity, no direct native or duplicate client implementation. Backend declaration count unchanged; 594 scoped Rust successes (42 Leptos SSR/contract), two ignored, 106 source mutation cases, hydrate WASM and production marketplace-financial server check passed. No deployed acceptance claimed. Payment defining portable DTO/trait imports now direct; three selected read carriers, seven direct GraphQL reads, REST/SSR proof and no detached local fallback. Payment native root remains for commands, checkout/provider lifecycle and journals. 651 distinct scoped Rust successes (including 42 SSR), two ignored, 106 source mutations; production marketplace-financial server compiled, strict Payment FBA and table passed. No deployed acceptance claimed. Selected Payment collection/create-status and admin collection/refund carriers now live in Payment ports; REST, GraphQL and storefront use authoritative optional selections, one serving admin implementation, exact response identity and amount proof. Native checkout admission and provider receipt/journal preserved; obsolete unmounted native admin handlers and error classifiers removed. Payment owner-root remains for checkout execution/compensation, financial/provider recovery and journals. Declaration counts unchanged. 663 distinct scoped Rust successes (621 backend/ports, 42 Admin SSR), two ignored, 106 source mutations and 16 direct guards; production marketplace-financial server compiled, strict Payment FBA/declaration and scoped remediation passed. Real host test authored, not run. Selected Payment checkout execution and compensation now defined in Payment ports; native registry no longer flows through Commerce checkout or native SSR. Exact selected response scope and immutable collection ID protect stage transitions and completed replay; unverified outcomes require reconciliation. Independent withdrawal prevents local provider reconstruction; native journal/event/recovery residual remains. 649 scoped Rust successes, two ignored, 114 source mutations, focused direct guards and strict FBA/declaration/remediation checks passed. Production marketplace-financial server and native Order storefront SSR library checks passed. Declaration counts unchanged. Checkout admission now uses a single defining Payment ports vocabulary and scope-bound selected Commerce reader; extending claims refuse invalid epoch or foreign scope, unwinding stays independent. Generation stamp moved into generic local Payment admission fence, selected by host and borrowed in the actual checkout transaction; exact receipt and Outbox admission transition roll back together on failure. The first collection binding now accepts only the selected authorization response and verifies the immutable Order/Cart/plan and exact collection scope before empty-cell CAS; subsequent checkpoints reassert the stored ID. The native Payment tenant-only lookup is removed. Provider journal/event recovery remains native. This cut passed 651 scoped Rust cases plus three checkout-schema SQLite reconciliation migration smoke cases (654 total), two ignored; 114 source mutations, focused direct guards, strict Payment FBA, remediation and locked table passed. Marketplace-financial production and Order storefront SSR libraries compiled. The new real-authorize/substituted-response test parks before capture or first binding; direct bare UUID and same-tenant rebind are refused. The redundant Commerce Payment orchestration and provider operation executor are deleted; the sole remaining test caller now uses the selected refund command, preserving the exact owner receipt and provider key. The checkout admin no longer imports native Payment errors; GraphQL refund reconciliation refuses retry for unknown or reserved effects. Marketplace provider event/financial recovery remains the final Payment-root boundary. Marketplace collection/refund reads now use the existing selected public Payment admin projection, including paid-event listener, inbox, operator, refund and chargeback recovery. Exact checkout/cart/order/plan and full capture or refund receipt proof is required before financial posting. Normalized provider event snapshot/status vocabulary moved to Payment ports; raw payloads stay private. The selected observer and processed event journal recovery capabilities remain the residual Payment-root dependency. This cut passed 674 scoped marketplace-financial Rust tests plus seven SQLite provider-event immutability/inbox/recovery/replay cases (681 total), two ignored, 140 source mutation/registry cases and selected Marketplace/Payment guards; production marketplace-financial server library compiled. Host selection regression authored, not run. Locked declaration totals unchanged. Removed 1163 lines across both obsolete executor files; 652 scoped Rust tests plus five SQLite migration/reconciliation cases passed (657 total), two ignored, and 140 source regression/registry fixtures passed. Marketplace-financial server production and Order storefront SSR libraries compiled. The broad ecommerce registry verifier still flags the separate Inventory retirement profile evidence mismatch; the locked FBA migration declaration table, Payment FBA and dependency guards pass. 650 scoped Rust successes, two ignored, 114 source mutations and strict FBA/declaration/remediation checks passed. Production marketplace-financial server and native Order storefront SSR libraries compiled. Declaration counts unchanged. The selected provider-event observer and normalized live callback now come from Payment ports; exact callback identity and bounded failures are checked before Marketplace reads, retaining native domain-apply → observer → processed checkpoint ordering. Historical journal paging/operator reads retain the Payment root; declaration counts unchanged. 676 scoped Rust cases passed, two ignored; 140 source regressions and marketplace-financial server production check passed. The additional SQLite repeat was cancelled while waiting for Cargo because free disk fell to 12 GiB. The final Payment journal cut selects one processed-event reader for worker paging and exact tenant/event operator retry; raw cursor advancement and saved failure proof are verified before effects. Observer remains independent. Removed duplicate direct sweep and native Payment normal/build dependency in standard and marketplace-financial graphs; dev fixture remains. Locked inventory: 71/44/97/9. 682 scoped Rust successes, two ignored, 140 source regressions, architecture/declaration/FBA/remediation checks and marketplace-financial server production compilation passed. Real native SQLite journal keyset, filtered-page progression and unchanged operator failure regression passed; actual host selection regression authored, not executed. Cart DTO, lifecycle, prepared checkout snapshot and pure pricing/context projection now consume the defining existing Cart ports package. Native owner guard/transaction and runtime composition remain open; declaration counts unchanged. 713 scoped Rust successes, two ignored, 17 Cart source mutation checks and marketplace-financial server production compile passed. Cart pricing observation and the three existing Cart public traits are now portable; scope counts unchanged. Selected runtime/atomic handle and transaction participant cut remains open. 719 scoped Rust cases, two ignored, 42 source/registry fixtures, strict FBA/declaration/architecture/remediation/ADR and production marketplace-financial check passed. The obsolete mutable Cart snapshot executor and raw native checkout/promotion implementations are removed. Bound atomic lifecycle adopts only the admitted handle preparation, and cached tenant/cart identity is proven. 717 scoped Rust cases, two ignored; 129 source regressions and production marketplace-financial compiled. Declaration counts unchanged. Journal and plan builder no longer synthesize native Cart readers; exact empty/nonempty marketplace scope, duplicate/foreign line refusal and bounded timeout are covered. 724 scoped Rust cases (two ignored), 112 source mutation fixtures, focused guards and marketplace-financial production compilation passed; native Cart composition/transaction edge remains. Selected native Cart transaction participant replaces direct CartService line proof and settlement. Explicit withdrawal rejects fresh effects; substituted proof refuses new intent and rolls back settlement/journal/Outbox. 725 Rust cases (two ignored), including three SQLite migration reconciliation smoke cases; 112 source mutation fixtures, focused gates and marketplace-financial production compilation passed. Native Cart host composition remains. Staged checkout now selects Cart admission and consumes an opaque public handle; validates exact scope, status/locked and monetary snapshot before checkpoint/replay, parking a substituted prepared receipt. 726 Rust cases (two ignored), including three actual server host tests; 132 source mutation fixtures and scoped guards passed; marketplace-financial production compilation passed. Native Cart shipping/runtime and other transport edges remain. [Checkout shipping-read carrier cutover](../../crates/modules/rustok-commerce/docs/implementation-plan.md#checkout-shipping-read-carrier-cutover): REST, GraphQL, native checkout and planner now consume selected public Fulfillment shipping reads directly; no native Cart carrier in those paths. Explicit withdrawal masks stale selection. Remaining promotion/storefront GraphQL adapters keep Cart root; counts unchanged. 723 scoped Rust cases (two ignored), 158 source-regression fixtures, strict FBA, architecture/remediation and marketplace-financial production check passed. [Selected Cart promotion](../../crates/modules/rustok-commerce/docs/implementation-plan.md#selected-cart-promotion-contract-in-graphql-and-admin-ssr): GraphQL and actual SSR consume the same bounded selected public port; preview proves exact request, write validates Cart identity, no hidden native runtime or duplicate SSR implementation. SSR direct Cart dependency removed; Commerce storefront adapter root remains. 732 scoped Rust successes (two ignored), 164 source regressions, FBA/remediation, marketplace-financial production/host target check and hydrate WASM passed. [Commerce native Cart root removed](../../crates/modules/rustok-commerce/docs/implementation-plan.md#commerce-native-cart-root-removed): defining portable responses, exact selected scope, no faux Cart crate alias. Explicit storefront withdrawal masks stale selection across GraphQL/HTTP/native. Normal/build Commerce excludes Cart (dev-only); 71 owners / 44 ports / 97 public / 8 owner-root. 727 scoped Rust successes (two ignored), 167 source-regression fixtures, focused guards, FBA/remediation and marketplace-financial server/host-target compile passed. [Selected Channel before pricing](../../crates/modules/rustok-commerce/docs/implementation-plan.md#selected-channel-locale-before-storefront-pricing-2027-01-01): saved Cart selector, explicit null reset revision checked under owner fence, historical receipt reuse; 582 scoped Rust successes, selected server/SSR compilation. |
| [`content`](../../crates/modules/rustok-content/docs/implementation-plan.md) [ports](../../crates/modules/rustok-content/ports/Cargo.toml) | [`CanonicalRouteResolver`](../../crates/modules/rustok-content/ports/src/lib.rs) | — | **P** search | Pass | Partial | Portable richtext cutover verified in the 700-test scope; [selected canonical route read](../../crates/modules/rustok-content/docs/implementation-plan.md#published-canonical-route-read--pass-2-2026-12-25) is now a real nested portable package, shared by SEO and storefront. Three portable and three native tests, two real alias/route regressions, the SEO error test and selected server/SSR builds passed; Content orchestration and additional consumers remain separate review. |
| [`customer`](../../crates/modules/rustok-customer/docs/implementation-plan.md) [ports](../../crates/modules/rustok-customer/ports/Cargo.toml) | [`CustomerReadPort`](../../crates/modules/rustok-customer/ports/src/lib.rs) | — | **P** profiles | Pass | Review | Verify profile scope and prevent cross-tenant customer disclosure. |
| [`deal`](../../crates/modules/rustok-deal/docs/implementation-plan.md) | [`DealSearchProjectionSource`](../../crates/modules/rustok-deal/src/integrations/mod.rs) | — | **P** search | No package | Empty source | Decide whether deal records may enter public Search. Verify the approved scope or exclusion. |
| [`docs`](../../crates/modules/rustok-docs/docs/implementation-plan.md) | [`DocsSearchProjectionSource`](../../crates/modules/rustok-docs/src/search_projection.rs) | flex | **P** search | No package | Review | Check document access after revision changes and Flex field updates. [Flex CodeGraph inventory](../../crates/modules/flex/docs/implementation-plan.md#cross-owner-flex-inventory--2026-12-24-codegraph-investigation): Flex is a manifest requirement; DOCS-04 has no verified live backend Flex caller yet. |
| [`finance`](../../crates/modules/rustok-finance/docs/implementation-plan.md) | [`FinanceSearchProjectionSource`](../../crates/modules/rustok-finance/src/integrations/mod.rs) | — | **P** search | No package | Empty source | Decide whether financial records may enter public Search. Verify the approved scope or exclusion. |
| [`flex`](../../crates/modules/flex/docs/implementation-plan.md) [ports](../../crates/modules/flex/ports/Cargo.toml) | [`FlexAttachedSchemaReadPort`](../../crates/modules/flex/ports/src/lib.rs), [`FlexAttachedValuesTransactionPort`](../../crates/modules/flex/ports/src/attached_values.rs) | — | — | Pass | Partial | [Flex CodeGraph inventory](../../crates/modules/flex/docs/implementation-plan.md#cross-owner-flex-inventory--2026-12-24-codegraph-investigation): six registered donors; Order values closed, Product values and schema ports partly selected, Forum and Auth/User ordinary value paths migrated; Taxonomy Category selected generic values, revision and hard-delete cleanup now implemented. Accounting annotations now use selected owner and Flex generic schema ports. Shared definition command authority, remaining schema selection, policy/Translation, Tenant and standalone reference semantics remain. The strict graph second pass requires a complete refreshed index. [Uniform Flex donor standard and conformity queue](../../crates/modules/flex/docs/implementation-plan.md#uniform-donor-conformity-queue): single historical definition adapter, canonical DTOs and schema fence; remaining owner-by-owner and scaffold evidence tracked explicitly. The opt-in native headless Flex scaffold now registers namespaced donors and consumes selected native transaction/value ports; generic values GraphQL, Translation target and FFA/standalone profiles remain pending. Mandatory [dynamic language acceptance](../../crates/modules/flex/docs/implementation-plan.md#mandatory-dynamic-language-and-locale-lifecycle-acceptance) verifies live Tenant language addition/default/disable/re-enable, exact authoring and fallback across all donor profiles; scoped static/build evidence is insufficient. [Selected Product attached-schema composition](../../crates/modules/flex/docs/implementation-plan.md#selected-product-attached-schema-composition-2027-01-01): one selected HTTP/event reader, contextual administration and storefront projection, preserved native transaction schema and explicit withdrawal. Verification recorded in the owner checkpoint. [Selected administrative definition directory](../../crates/modules/flex/docs/implementation-plan.md#selected-administrative-definition-directory-2027-01-01): mounted list/find and policy observations now use the selected bounded full directory; 123 Rust tests (one ignored), strict Flex layout and Product/Flex production + historical Product fixture compile passed. [Selected receipt-bound definition create](../../crates/modules/flex/docs/implementation-plan.md#selected-receipt-bound-definition-create-2027-01-01) now shares one native executor, owner permission/admission, generation lock, Outbox and immutable receipt. 128 Rust tests (one ignored), two affected source boundary tests, strict Flex layout, Product/Flex production + historical Product create fixture compilation, Leptos SSR and scoped Next TypeScript passed. [Selected receipt-bound update/reactivation](../../crates/modules/flex/docs/implementation-plan.md#selected-receipt-bound-definition-update-2027-01-01) shares the tagged journal and uses exact locked predecessor CAS plus monotonic definition timestamp. 133 Rust tests (one ignored), one ABA repeat, two source boundary tests, strict Flex layout and Product/Flex production + historical fixture compile passed; [Selected receipt-bound deactivate/reorder](../../crates/modules/flex/docs/implementation-plan.md#selected-receipt-bound-definition-deactivate-and-reorder-2027-01-01) shares the original owner transaction and full-set CAS; reorder now atomically persists existing row-updated events and one receipt. 136 Rust tests (one ignored), two source boundary tests, strict Flex layout and Product/Flex production + historical Product fixture compile passed. The four administrative definition mutation commands now share one selected authority/journal. [Selected standalone Tenant transaction](../../crates/modules/flex/docs/implementation-plan.md#selected-standalone-tenant-locale-transaction-2027-01-01): all eight locale-dependent native standalone operations replace direct Tenant SQL with the same host-selected policy as generic donor admission; exact tenant/default proof, withdrawal and transaction snapshot preserved. 196 scoped Rust cases, strict layouts and source checks passed; Product/Flex/Taxonomy production server and affected selected/Translation fixtures compile. No new owner-root or portable pair. [Selected attached exact authoring locale](../../crates/modules/flex/docs/implementation-plan.md#selected-attached-authoring-locale-2027-01-01): six mounted native donor update paths now admit enabled exact language through selected Tenant on the existing write transaction; all-locales clear retains its separate lifecycle. 532 scoped Rust cases, strict layouts and targeted source guards passed; the combined Product/Flex/Order/Forum/Accounting/Taxonomy server and affected integration targets compile. Ordinary donor-specific and remote/display locale acceptance remains open. [Independent standalone operation locale](../../crates/modules/flex/docs/implementation-plan.md#independent-standalone-operation-locale-2027-01-01): exact typed language passed through REST/GraphQL; physical namespace/Modules and transactional events retained; obsolete Tenant authoring port removed; 193 verified Rust cases. |
| [`forms`](../../crates/modules/rustok-forms/docs/implementation-plan.md) | [Submission intake](../../crates/modules/rustok-forms/docs/README.md) | email | **P** email | No package | Review | Check persisted submission and Email retry without duplicate intake. |
| [`forum`](../../crates/modules/rustok-forum/docs/implementation-plan.md) | [`ForumModerationReportPort`](../../crates/modules/rustok-forum/src/moderation_report.rs) | content, events, media, taxonomy | **P** channel, flex, media, moderation, notifications, profiles, reactions, search / **R** flex | No package | Partial | Profiles mention contract, portable richtext/content and Reactions cutovers verified; Moderation now uses portable subject contracts and native registry; Notifications source and reconciliation now use its portable/native registration packages (owner dev-only); the Flex owner root is historical migration-only (MP-05). Selected native Flex storage covers admitted administration, ordinary Topic create/edit/import and bounded detail/list projections via one host binding; the serving feature no longer activates Flex attached runtime. Reversible deletion and visibility verified; remote evidence open. [Flex CodeGraph inventory](../../crates/modules/flex/docs/implementation-plan.md#cross-owner-flex-inventory--2026-12-24-codegraph-investigation): ordinary Topic paths migrated following the inventory; separate schema/locale/lifecycle review stays open. [Transparent storage](../../crates/modules/rustok-forum/docs/implementation-plan.md#storage-isolation): all Forum test targets compile; 397 scoped Rust tests passed, native Admin/Storefront SSR compiled. Category audience/discovery and inherited policy reads use the same admitted scope. Topic richer audience is now scope-bound with a common normalized policy reader/writer (401 Rust cases, 32 source mutation checks, selected server and two PostgreSQL fixtures compile); Topic/Reply create policy and authorizations now use the admitted binding and common owner facts/selector logic (388 Rust cases, 62 mutation cases, selected server compiled); moderation policy/authorization and native writer admission use the existing scope and shared selector/facts owners (414 executed Rust cases, six PostgreSQL fixtures not run, 84 mutation cases, Forum test targets and selected server compiled); moderation and report command entry owners now retain the admitted scope (424 executed Rust cases, 584 mutations, 263 Taxonomy edges, SSR and server/Starter compiled); trusted moderation effect adapter now also uses the bound storage admission and canonical writer/receipt transaction (379 executed Rust cases, 60 source mutations, distribution lost-response and server Forum+Moderation compiled); managed category audience now uses one bound read/write owner with shared selector persistence (403 Rust cases, 590 mutations, server and PostgreSQL test target compile); import/export now retain bound native envelopes and one atomic selected owner (414 executed Rust cases, 14 source guards, Flex guard, selected server compiled); Search projection, result and category audience scope now carry one admitted binding through selected providers; duplicate base-only executor removed, exact locale/author proof guarded (394 Forum Rust cases, four Search consumer source tests, nine source guards, selected server and five PostgreSQL/Iggy fixtures compile); read-only reconciliation and historical alias backfill are now scope-bound through shared snapshot/write fencing (379 Rust cases, six source guards, eight executor mutation tests, selected server profile compiled); selected recipient and Reactions subject/current-content revision now retain the admitted binding and exact recipient proof (372 Rust cases, 11 source guards, Forum, native SSR and selected server compile); recipient capability withdrawal now retries without anonymous substitution (369 Rust cases, seven source guards, seven mutation checks and selected server compile; locked table unchanged); [Selected Channel SEO](../../crates/modules/rustok-forum/docs/implementation-plan.md#selected-channel-publication-for-forum-seo-2027-01-02): request-bound exact language candidates, canonical/alternate exclusion and independent authoring; 366 Rust cases, three source guards, selected server compile; locked counts unchanged. Strict Forum lint still requires its canonical portable ports package. [Exact storefront route and Topic publication](../../crates/modules/rustok-forum/docs/implementation-plan.md#storefront-route-and-exact-topic-publication-2027-01-02) now use selected Channel proof, canonical language and audience checks; 378 Rust cases, native SSR/server compile, five source guards. [Selected Topic list](../../crates/modules/rustok-forum/docs/implementation-plan.md#storefront-topic-list-publication-2027-01-02): exact translation before keyset and search, policy-revision cursor, selected Taxonomy labels, 372 Rust cases, six source guards, native SSR/server compile; public/authenticated/unread/native widget Topic selection. [Selected Category publication](../../crates/modules/rustok-forum/docs/implementation-plan.md#storefront-category-publication-2027-01-02): strict Taxonomy identity/hierarchy, configured copy and ancestor pruning before output; 397 Rust cases, nine source guards, 524 mutations, SSR/server and PostgreSQL fixture compile; SEO shares owner. [Selected Reply publication](../../crates/modules/rustok-forum/docs/implementation-plan.md#storefront-reply-publication-2027-01-02): exact saved body/relation revision and selected cursor before paging; 376 Rust cases, eight source guards, four mutations, SSR/server compile. [Independent REST/GraphQL and historical quote publication](../../crates/modules/rustok-forum/docs/implementation-plan.md#independent-restgraphql-owner-and-historical-quote-publication-2027-01-02): neutral owner fallback and exact selected historical revision, 409 Rust cases, eight guards, four mutations, SSR/server compile. [Selected Widget Preview](../../crates/modules/rustok-forum/docs/implementation-plan.md#selected-channel-widget-preview-2027-01-02): exact candidate SQL and audience recheck before counting, shared scoped reply cursor; 382 Rust, seven guards, eight mutations, Admin/Storefront SSR and server compile. [Member-card and native Topic continuation](../../crates/modules/rustok-forum/docs/implementation-plan.md#selected-member-card-presentation-and-native-topic-continuation-2027-01-02): defining Profiles audience, selected Channel presentation and same selected keyset owner, 380 Rust cases, eleven guards, 25 source regressions; SSR/server compiled. [Selected sitemap candidate contract](../../crates/modules/rustok-seo/docs/implementation-plan.md#selected-sitemap-candidate-contract-2027-01-02-verification-pending): implementation and source checks present, Rust verification pending. Scoped persisted sitemap, remaining write facts and live evidence remain. |
| [`fulfillment`](../../crates/modules/rustok-fulfillment/docs/implementation-plan.md) [ports](../../crates/modules/rustok-fulfillment/ports/Cargo.toml) | [`ShippingOptionReadPort`](../../crates/modules/rustok-fulfillment/ports/src/lib.rs) | — | — | Pass | Partial | Cart consumes a selected shipping reader through the public contract; 108 scoped tests include missing owner, wrong scope/currency, timeout and rollback. Other Fulfillment consumers remain reviewable. |
| [`groups`](../../crates/modules/rustok-groups/docs/implementation-plan.md) | [`GroupTaxonomyPort`](../../crates/modules/rustok-groups/src/ports/taxonomy.rs) | — | **P** moderation, notifications | No package | Queued | Category scope and direct tag-port rollback verified on SQLite; no group-level tag mutation claim. Notifications source uses portable/native registration; Moderation uses its named portable/native package; no foreign owner root remains. |
| [`inventory`](../../crates/modules/rustok-inventory/docs/implementation-plan.md) [ports](../../crates/modules/rustok-inventory/ports/Cargo.toml) | [`ProductVariantInventoryReferenceReadPort`](../../crates/modules/rustok-product/ports/src/inventory_reference.rs) | events, product | **P** product | Pass | Partial | Selected public availability read and storefront identity port; nonlocking policy reads verify scope without Product tables. Selected native SKU lock for reservation/quantity and reverse stock lifecycle use public declarations. Deletion lock, baseline cursor, source parent proof and reverse stock reads now traverse the native reference contract; 170 scoped Rust tests, 46 source-contract cases and Commerce server/Inventory Admin SSR checks passed. Normal/build Cargo graph is now free of Product runtime; dev tests keep the real owner. Official strict owner layout passes; selected Commerce server, Inventory Admin SSR and Cart Storefront SSR compile, and Commerce and Distribution test targets and the two migration smoke targets type-check. No remote reservation claim. [Product CodeGraph inventory](../../crates/modules/rustok-product/docs/implementation-plan.md#cross-owner-public-contract-inventory--2026-12-23-codegraph-audit): separate Inventory Admin SSR still constructs Product CatalogService for list/detail; root Inventory runtime cutover remains complete. |
| [`media`](../../crates/modules/rustok-media/docs/implementation-plan.md) [ports](../../crates/modules/rustok-media/ports/Cargo.toml) | [`LocalizedMediaImportPort`](../../crates/modules/rustok-media/ports/src/localized_import.rs) | — | — | Pass | Queued | Revoke AI intent before import and retry a committed import by identity. |
| [`messenger`](../../crates/modules/rustok-messenger/docs/implementation-plan.md) | [`MessengerPort`](../../crates/modules/rustok-messenger/src/ports/messenger_port.rs) | — | **P** notifications | No package | Review | Source provider and selected registration without Notifications runtime; verify channel membership before message reads and delivery. |
| [`moderation`](../../crates/modules/rustok-moderation/docs/implementation-plan.md) [ports](../../crates/modules/rustok-moderation/ports/Cargo.toml) | [`ModerationCommandPort`](../../crates/modules/rustok-moderation/ports/src/operations.rs) | — | — | Pass | Partial | Portable subject, reports/cases and recovery plus separate native registration; targeted strict layout passed. [Public contract separation](../../crates/modules/rustok-moderation/docs/implementation-plan.md#public-contract-separation): 463 scoped Rust cases and five PG fixture builds, no live PG. Replay a case decision and verify exactly one authorized owner effect. |
| [`navigation`](../../crates/modules/rustok-navigation/docs/implementation-plan.md) | [Localized menu lookup](../../crates/modules/rustok-navigation/docs/README.md) | channel | **P** channel | No package | Review | Test slot resolution across tenants, channels and missing locales. |
| [`newsletter`](../../crates/modules/rustok-newsletter/docs/implementation-plan.md) [ports](../../crates/modules/rustok-newsletter/ports/Cargo.toml) | [`NewsletterCampaignPort`](../../crates/modules/rustok-newsletter/ports/src/lib.rs) | email | — | Pass | Partial | [Pass 1 response contract](../../crates/modules/rustok-newsletter/docs/implementation-plan.md#public-contract-response-validation-pass-1): validated slug construction/wire, exact source/unique non-nil identities, canonical effective locale and budget. 8 portable tests, selected SQLite host and independent native source passed, CodeGraph refreshed and both directions re-traced for this operation. [Separate native registration](../../crates/modules/rustok-newsletter/docs/implementation-plan.md#separate-portable-and-native-registration-pass-2) now uses the existing embedded bridge pattern; all-feature portable graph, strict layouts, 20 source cases, 13 focused Rust tests including the actual Blog SQLite consumer and refreshed CodeGraph pass. Other operations, subscription withdrawal and delivery replay remain open. |
| [`notifications`](../../crates/modules/rustok-notifications/docs/implementation-plan.md) [ports](../../crates/modules/rustok-notifications/ports/Cargo.toml) | [`NotificationSourceProvider`](../../crates/modules/rustok-notifications/ports/src/provider.rs) | — | — | Pass | Partial | Portable source/reconciliation and separate native registration; targeted strict layout passed. [Source contract separation](../../crates/modules/rustok-notifications/docs/implementation-plan.md#public-source-contract-separation): 99 distinct scoped Rust cases; all three consumer normal/build graphs are root-free. Verify recipient filtering before inbox counts and pagination. |
| [`order`](../../crates/modules/rustok-order/docs/implementation-plan.md) [ports](../../crates/modules/rustok-order/ports/Cargo.toml) | [`TenantOrderStatusReadPort`](../../crates/modules/rustok-order/ports/src/tenant_status.rs) | — | **P** channel, flex | Pass | Partial | Selected native Flex storage port covers admitted admin read, update and clear, ordinary Order creation and locale-aware projections. Order removes the normal/build Flex owner dependency. Commerce host composition binds the selected native Order authority through read/admin/post-order, checkout creation/recovery and compensation; residual concrete Commerce → Order compatibility calls remain under review. Hidden Order → Tenant default-locale SQL remains for the second CodeGraph/SQL pass. Disable AI enrichment and recheck tenant-wide Order read authority. Order Storefront completion now selects the public Product read port through Commerce orchestration; the UI package direct Product runtime edge is removed. [Flex CodeGraph inventory](../../crates/modules/flex/docs/implementation-plan.md#cross-owner-flex-inventory--2026-12-24-codegraph-investigation): ordinary value storage cutover is complete; historical definition control plane and Tenant locale remain separate. Portable checkout identity, completion, compensation and settlement defining contracts; owner runtime adapters retain original lifecycle and transaction authority. [Selected Order locale](../../crates/modules/rustok-order/docs/implementation-plan.md#selected-order-locale-policy-2027-01-01): ordinary create, default reads and missing lifecycle language consume the selected Tenant transaction projection; new localized creation holds Tenant authoring fence and validates exact enabled language before effects. 131 scoped Rust cases passed, production Commerce/Flex server and SSR library plus affected integration fixtures compile; locked metadata adds the Order → Tenant portable pair without an additional owner-root edge. [Channel-owned language transaction and frozen checkout](../../crates/modules/rustok-order/docs/implementation-plan.md#channel-owned-language-transaction-and-frozen-checkout-evidence-2027-01-01): Tenant pair replaced by Channel, selected exact scoped authoring, immutable checkout locale, provider-independent historical reads; verified 634 scoped Rust successes, 36 source mutation tests and selected production compilation. |
| [`page_builder`](../../crates/modules/rustok-page-builder/docs/implementation-plan.md) [ports](../../crates/modules/rustok-page-builder/ports/Cargo.toml) | [`PageBuilderPreviewRenderingPort`](../../crates/modules/rustok-page-builder/ports/src/preview_port.rs) | — | — | Pass | Partial | Native capability DTOs, contextual renderer/store ports and reviewed publication runtime identity now have an independent contract package. Pages and both admin composition surfaces import it directly. The follow-up exposes portable health/rollout policy and scenario baseline/snapshot, integrity, release policy and contextual baseline store; sampling and candidate rendering remain native. Static artifact and materialization envelopes and their digest verification now also use the existing ports package; native rendering and sanitized-source revalidation remain distinct. The document format, inert shared Blog/Shop/Forum slot schemas and static render policy also move to ports without changing native admission or UI markup. Static policy/resource manifests and the sanitized-source envelope now join them; the native full-source verifier still runs at every publication/rebuild/preview gate. The fixed-policy static engine, actual document renderer and scenario release inspector now implement portable operation interfaces; Forum layout projections, route placement and strict artifact-local HTML inspection use the opt-in ports validator. The scenario evaluator is now supplied by the registered module host binding and rejects a missing/withdrawn binding if a baseline must be evaluated. The trusted native module also registers the static engine and renderer independently. Pages now selects them for editor/layout/starter preview, layout freshness and exact retained-source rebuild; explicit withdrawal is fail-closed, freshness becomes Unverified, and immutable reads/receipt replay remain provider-free. The root declaration for Pages is now removed: reviewed publish and the explicit owner receipt/provenance transaction share the host-selected static engine. Pages root imports are dev-only fixtures; immutable reads and receipt replay stay provider-free. Final owner-dependency cut: 524 scoped Rust tests passed, plus the augmented owner rollback/withdrawal repeat; production starter typecheck and PostgreSQL fixture compilation passed. No runtime/deployed acceptance; separate cold starter dev fixture and full host/CLI binary checks remain open. Preview/rebuild selection cut on `9369ab056d`: 506 distinct scoped tests and one augmented GraphQL repeat passed; independent static/renderer withdrawal, exact rebuild replay, Unverified freshness and identical public landing are covered. Selected scenario / artifact validation cut on `9369ab056d`: 493 scoped Rust tests, 23 isolated repeats, storefront hydrate/inline-edit check, real module registry host transfer with withheld publication and exact replay passed; no deployed-service acceptance. Native operation cut on `9369ab056d`: 1040 scoped Rust cases, 27 isolated repeats, hydrate/inline-edit compile and architecture/table/source checks passed; repaired an existing missing feature-gated Fly Leptos real-DOM re-export. Latest sanitization evidence cut on `9369ab056d`: 411 scoped backend/SSR tests and 25 repeated isolated ports cases passed, plus architecture/table and focused source gates; no new deployed execution claim. Document/slot cut on `9369ab056d`: 1031 distinct scoped Rust cases, 22 standalone repeats, both hydrate checks and 92 scoped Next cases passed. Wider Next admin navigation assertion remains separately stale. Prior artifact cut: 421 backend/SSR tests, 12 standalone repeats, zero final failures. Prior follow-up: 947 distinct scoped cases (424 backend/SQLite/SSR + 523 admin), ten isolated repeats and WASM hydrate check passed; actual PostgreSQL/deployed/remote/browser evidence remains open. The locked combined packaging packet passed 419 tests, isolated ports passed the same five contract tests without owner runtime, and strict FBA owner layout passed; 523 actual SSR admin unit tests also passed (942 distinct tests, plus the isolated five repeated; zero failures). Pages admin WASM hydrate check also passed. Keep preview authorization separate from static rendering; remote/independent binding remains unverified. |
| [`pages`](../../crates/modules/rustok-pages/docs/implementation-plan.md) | [`PageCacheInvalidationPort`](../../crates/modules/rustok-pages/src/cache_invalidation.rs) | content, events, page_builder | **P** channel, page_builder, search | No package | Review | [Pages-owned lifecycle DTO cutover](../../crates/modules/rustok-pages/docs/implementation-plan.md#content-runtime-dependency-removal-public-contract-migration-pass-1): source removes direct Content runtime declarations and the locked Pages/SSR Storefront normal/build graph contains no Content runtime; Storefront configured tenant fallback now uses selected Tenant ports (no direct Tenant root); unscoped legacy home/section settings use the selected Modules reader only after Channel confirms no rows; admitted Web workspace global URL defaults use that same selected reader. Builder admission now selects exact Modules grant and transactional readers; admin homepage locale reads use neutral `LocalePolicyPort`. Exact grant, SQLite owner/consumer/fixture and actual host withdrawal regression packet passed (940 scoped tests, zero final failures; 67 ignored). Page-options admission selects the existing active Channel identity port. Directory, assignment workspace and Web routing profile reads now use the selected Channel homepage admin projection; all three reads passed 289 scoped unit/SQLite tests plus 1 selected/withheld actual `mod-pages` host test; zero failures. Receipt-bound assignment/Web routing commands now select the independent Channel write port; Channel runtime is dev-only in Pages, and paired UI retry keys are carried through GraphQL. 476 scoped Rust (including actual server host selection) and 2 Next journal tests plus scoped TypeScript passed, zero failures. Final scoped unit and SQLite/SSR integration packet: 151 + 23 + 57 = 231 passed, zero failures; PostgreSQL and deployed-profile acceptance remain open. Verify published revisions after invalidation and reject expired previews. The latest locked metadata removes Tenant runtime and portable imports from Pages. The Page Builder reviewed runtime identity is now a direct ports import; the follow-up uses the same ports package for health/rollout and scenario-baseline contracts. Stored artifact-envelope verification, integrity audit, document-wire marker, Blog/Shop/Forum slot templates and static preview policy now consume portable contracts directly; the direct owner-root edge to Builder is removed; reviewed publication and exact provenance now use the same host-selected native static port. Native imports are dev-only fixture references. Locked normal/build tree confirms the removal. 524 scoped Rust tests passed including both owner aggregate rollback failures, selected/withheld actual compilation and exact receipt replay; starter production typecheck passed. Static landing and document rendering are host-selected for preview, freshness and exact rebuild; missing required bindings fail closed. Published layout freshness is Unverified without its selected static engine. Preview/rebuild selection passed 506 scoped Rust cases and one augmented GraphQL repeat; no new deployed or remote acceptance. Scenario evaluation selects the registered native host binding, including explicit withdrawal; Forum layout consumes the artifact-local strict ports validator directly. Immutable read/receipt replay paths do not require a live provider. The selected scenario / artifact validation cut passed 493 scoped Rust tests, 23 isolated repeats and storefront hydrate/inline-edit typecheck; missing/withheld baseline execution fails closed before artifact or receipt writes. The native operation cut passed 1040 scoped Rust cases and 27 isolated repeats plus both hydrate/inline-edit checks. The document/slot cut passed 508 backend/SSR and 523 admin tests, 22 isolated repeats, two hydrate checks, and 92 targeted Next tests. The retained artifact cut passed 421 scoped backend/SSR tests (plus 12 standalone repeated), including audit, cache and rollback; prior follow-up passed 424 scoped backend/SSR and 523 admin tests, with the isolated portable and WASM checks also green; no GraphQL/wire or retained hash changes. [Selected Channel homepage language admission](../../crates/modules/rustok-pages/docs/implementation-plan.md#channel-owned-homepage-language-admission-2027-01-01): no Tenant-backed locale reader, exact Channel scope and fresh policy fencing, 284 scoped Rust successes across both owners/ports and Starter SQLite, selected embedded storefront/Starter build and affected integration target compilation. Public delivery fallback remains. [Mounted public delivery languages](../../crates/modules/rustok-pages/docs/implementation-plan.md#channel-owned-public-delivery-language-selection-2027-01-01): exact Channel proof, candidate-filtered metadata/list counts/immutable artifacts and aliases across REST, GraphQL and Leptos; 207 scoped Rust successes, focused guards and selected server/fixture compile. [SEO route language admission](../../crates/modules/rustok-pages/docs/implementation-plan.md#channel-owned-seo-route-language-admission-2027-01-01): exact selected policy, metadata and bound language alternates; grouped API/Pages/SEO/contract packet 510 tests. Scoped sitemap and Translation remain. |
| [`party`](../../crates/modules/rustok-party/docs/implementation-plan.md) | [`PartySearchProjectionSource`](../../crates/modules/rustok-party/src/integrations/mod.rs) | — | **P** search | No package | Empty source | Decide whether counterparty data may enter public Search. Verify the approved scope or exclusion. |
| [`payment`](../../crates/modules/rustok-payment/docs/implementation-plan.md) [ports](../../crates/modules/rustok-payment/ports/Cargo.toml) | [`PaymentCollectionPort`](../../crates/modules/rustok-payment/ports/src/collection.rs) | — | — | Pass | Review | Resolve an uncertain collection by identity before repeating a charge. |
| [`pricing`](../../crates/modules/rustok-pricing/docs/implementation-plan.md) [ports](../../crates/modules/rustok-pricing/ports/Cargo.toml) | [`POSTGRES_BASE_PRICE_REVISIONS`](../../crates/modules/rustok-pricing/src/index_projection.rs) | product, region | **P** channel, product, region | Pass | Partial | Native Pricing server feature consumes the host-selected Channel and Region contracts; standalone Pricing selects only the Channel-owned active-selection adapter without the Channel root or write/reference participants. Region currency reads and native borrowed snapshot proof are selected explicitly; 108 scoped Rust tests passed, server and four SSR profiles and Commerce/Distribution test targets compile. The reverse Product pricing lifecycle and native SKU reference now use the portable Product ports; 715 owner/Commerce tests passed including transaction/outbox rollback and foreign SKU refusal; strict Clippy, server/four SSR profiles and all selected consumer test targets compile. Direct price commands and native SKU reads now select the public reference and Product revision participant; 718 Rust tests (99 Commerce Pricing) and 17 source-contract tests passed, including canonical write facade, last unscoped event and durable rollback. Clippy, server/four SSR, service and consumer test-target compilation passed. PostgreSQL refresh-ledger test compiles; execution remains open. Catalog/replay, tenant-scoped preview, named quote and Index baseline now consume the selected Product contracts or trusted composition-owned source; both Pricing normal/build feature graphs exclude Product runtime. The owner remains only a dev fixture. Full cutover verification: 812 executed Rust tests, 102 source-contract tests, table/inventory guards, strict Clippy, server/four SSR, service, affected consumer test-target and checkout migration smoke compilation passed. PostgreSQL named snapshot and Index baseline execution remain open. Nine read and four write operations, Price List identity lifecycle, DTOs and safe error presentation now reside in Pricing ports. Pricing Admin selects host read/write capabilities; no direct native Pricing/Product owner runtime remains in its SSR graph. Four selected writes now admit durable owner receipts and compare optional expected state under native locks; Price List scope/rule publish typed policy facts without fabricated base-price Index refresh. 377 scoped Rust tests passed (actual SQLite Outbox and Pricing GraphQL), 18 source checks, PostgreSQL base-revision trigger proof and locked default server/SSR compilation passed. Unmounted lifecycle events, remote writes and contextual cache delivery remain open. Standalone Channel residual removed: 208 scoped Rust tests including actual PostgreSQL 16.13 and Pricing gRPC process, 53 source mutation checks, locked standalone production binary check, strict Pricing layout and base/gRPC-client Channel ports purity passed. Invalid Channel does not contact Product; active Channel reaches the selected Product endpoint and times out without local fallback. Full positive two-owner process evidence remains open. |
| [`product`](../../crates/modules/rustok-product/docs/implementation-plan.md) [ports](../../crates/modules/rustok-product/ports/Cargo.toml) | [`ProductTaxonomyPort`](../../crates/modules/rustok-product/src/ports/taxonomy.rs) | taxonomy | **P** brand, channel, flex, media, pricing, search, taxonomy / **R** flex | Pass | Partial | [Product → Taxonomy](#product-and-groups--taxonomy) native tag reuse/rollback verified. [Full CodeGraph boundary inventory](../../crates/modules/rustok-product/docs/implementation-plan.md#cross-owner-public-contract-inventory--2026-12-23-codegraph-audit): Brand native admission and deletion lifecycle implemented (selected native authority), Bundles/Relations structural proof and Listing identity migrated, Inventory/Product Admin native bypass and storefront fallback removed, schema/media/shipping/Taxonomy declarations published, approved migration-only Flex and service-only Events. Other audit rows remain open; Brand directory/read contracts and legacy invalid association repair remain separate work. Named Search phase: selected narrow Product transaction contract replaces the concrete catalog carrier in Distribution, storage-neutral Search axis DTOs and separately selected Product pricing proof. Flex historical migration-only dependency is retained under MP-05 and standalone Events selection now uses [the native publisher bridge](../../crates/modules/rustok-events-module/docs/implementation-plan.md#native-database-publisher-contract-separation-2026-12-25); strict layout, locked dependency graph and standalone Product service build pass; raw domain-owner counts unchanged. Named Search verified: 654 regular Rust cases, 3 actual PostgreSQL 16.13 cases (including sparse load), 128 source-contract cases. Foreign deletion/cascade verified through Product commands with native selected Pricing/Inventory, surviving dependent reads, atomic refresh clocks and Outbox rollback/replay. Product owns the declared native Collection candidate relation; 553 regular Rust + 7 actual PostgreSQL 16.13 cases, 188 source checks. One pre-existing Commerce metadata fixture unchanged. [Flex CodeGraph inventory](../../crates/modules/flex/docs/implementation-plan.md#cross-owner-flex-inventory--2026-12-24-codegraph-investigation): actual Product value ports are selected; selected Category cleanup now shares the host-bound native participant across Product and Blog; Flex schema composition still needs its uniform authority review. [Selected Product attached-schema composition](../../crates/modules/flex/docs/implementation-plan.md#selected-product-attached-schema-composition-2027-01-01): one selected HTTP/event reader, contextual administration and storefront projection, preserved native transaction schema and explicit withdrawal. Verification recorded in the owner checkpoint. Embedded attached authoring now forwards exact locale to selected transaction admission before owner mutation; disabled-language rollback and locale-independent clear verified in the 532-case [Flex/Tenant packet](../../crates/modules/flex/docs/implementation-plan.md#selected-attached-authoring-locale-2027-01-01). [Channel-owned SEO route languages](../../crates/modules/rustok-product/docs/implementation-plan.md#channel-owned-seo-public-route-language-selection-2027-01-01): shared handle executor, exact single/batch metadata and cover alt selection; 337 Product tests passed (three ignored). |
| [`product_bundles`](../../crates/modules/rustok-product-bundles/docs/implementation-plan.md) [ports](../../crates/modules/rustok-product-bundles/ports/Cargo.toml) | [`ProductBundlesReadPort / ProductBundlesWritePort`](../../crates/modules/rustok-product-bundles/ports/src/lib.rs) | product | **P** product | Pass | Partial | Commerce selects portable owner reads and receipt-bound commands. Selected native Product structural reference proof; no Product runtime import. Native composite FKs and caller-owned receipt transaction remain. 26 scoped Rust tests passed including SQLite cascade/replay and mounted Commerce; four PostgreSQL snapshot tests now executed successfully; the integrated Product deletion/Outbox rollback/replay regression passed on PostgreSQL 16.13. Locked default server and Commerce GraphQL parity target compiled after merged main. |
| [`product_relations`](../../crates/modules/rustok-product-relations/docs/implementation-plan.md) [ports](../../crates/modules/rustok-product-relations/ports/Cargo.toml) | [`ProductRelationsReadPort`, `ProductRelationsWritePort`](../../crates/modules/rustok-product-relations/ports/src/lib.rs) | product | **P** pricing, product | Pass | Partial | Selected Product structural proof holds source lock and preserves target FK/reorder/receipt semantics. Commerce selects the public Relations owner for read, recommendation and receipt-bound commands. Native FK target deletion keeps identity integrity; live Relations projections expose dense logical ordering. PostgreSQL public Product unpublish/delete and recommendation withdrawal, receipt replay and candidate snapshot verified. No direct foreign owner root remains. |
| [`profiles`](../../crates/modules/rustok-profiles/docs/implementation-plan.md) [ports](../../crates/modules/rustok-profiles/ports/Cargo.toml) | [`ProfileSummaryReader`](../../crates/modules/rustok-profiles/ports/src/provider.rs) | media, social_graph, taxonomy | **P** media, social_graph, taxonomy | Pass | Native tests | Selected Social Graph privacy and Taxonomy tag bindings; Forum mention contract. Zero foreign runtime imports; native transaction rechecks remain explicit. Remote deployment separate. |
| [`reactions`](../../crates/modules/rustok-reactions/docs/implementation-plan.md) [ports](../../crates/modules/rustok-reactions/ports/Cargo.toml) | [`ReactionWritePort`](../../crates/modules/rustok-reactions/ports/src/provider.rs) | events | — | Pass | Native tests | 621 scoped tests including portable, Blog/Forum and PostgreSQL/host evidence. Terminal Blog and reversible Forum deletion preserved. Independent transport still separate. |
| [`region`](../../crates/modules/rustok-region/docs/implementation-plan.md) [ports](../../crates/modules/rustok-region/ports/Cargo.toml) | [`RegionReadPort`, `RegionTaxPolicyReadPort`](../../crates/modules/rustok-region/ports/src/lib.rs) | — | — | Pass | Native tests | Portable Region reads and tax-policy projection; Cart retains the selected native transaction snapshot. 132 scoped tests including PostgreSQL and two actual host cases. Remote adoption not claimed. |
| [`seo`](../../crates/modules/rustok-seo/docs/implementation-plan.md) | [`SeoMediaAssetReadProvider`](../../crates/modules/rustok-seo/src/services/mod.rs) | content | **P** content, media | No package | Review | [Selected Tenant background read](../../crates/modules/rustok-seo/docs/implementation-plan.md#selected-tenant-background-read--pass-2-2026-12-25): ten bulk/sitemap operations use one exact bounded selected Tenant read; four targeted tests, SQLite sitemap rollback, selected server build and seven source checks passed, Tenant root dev-only. The selected Content canonical route port now also removes Content runtime; Cache owner-native value storage now eliminates the last declared foreign runtime root; live Media fallback and other SEO acceptance evidence remain. Current neutral context selection removes the direct Tenant ports declaration. [Channel-owned public target language admission](../../crates/modules/rustok-seo/docs/implementation-plan.md#channel-owned-public-target-language-admission-2027-01-01): request-bound neutral context, Pages exact candidates, public result and overlay fence, 510 scoped Rust tests, selected embedded server compile and locked graph unchanged; other owners and scoped persisted sitemap remain open. [Provider language selection](../../crates/modules/rustok-seo/docs/implementation-plan.md#blog-product-and-taxonomy-provider-language-selection-2027-01-01): common request scope and exact candidate grammar; 976 scoped Rust tests, four ignored, selected server profile compiled and graph unchanged. [Selected sitemap candidate contract](../../crates/modules/rustok-seo/docs/implementation-plan.md#selected-sitemap-candidate-contract-2027-01-02-verification-pending): shared admitted identity, exact selected batch, one collector; source checks and five mutations passed, grouped Rust verification paused for resource pressure. Persisted Channel scope remains open. |
| [`social_graph`](../../crates/modules/rustok-social-graph/docs/implementation-plan.md) [ports](../../crates/modules/rustok-social-graph/ports/Cargo.toml) | [`SocialGraphPrivacyReadPort`](../../crates/modules/rustok-social-graph/ports/src/lib.rs) | events, index | **P** iggy_connector, index | Pass | Partial | [Native consumer and receipt boundary](../../crates/modules/rustok-social-graph/docs/implementation-plan.md#native-consumer-and-receipt-boundary-pass-2-2026-12-25): Events/Outbox runtime roots removed; 57 owner, 21 host, 17 native tests, 13 focused reruns and real PostgreSQL guard passed. The [selected Index mutation projection](../../crates/modules/rustok-social-graph/docs/implementation-plan.md#selected-index-mutation-projection--pass-2-2026-12-25) eliminates direct mutation/schema stores from the live consumer (10 focused tests, real selected factory, same-transaction rollback); the [selected structured privacy read](../../crates/modules/rustok-social-graph/docs/implementation-plan.md#selected-structured-index-privacy-read--pass-2-2026-12-25) removes the privacy query runtime type and verifies exact projected identities (20 focused tests); the [selected schema and replay publication](../../crates/modules/rustok-social-graph/docs/implementation-plan.md#selected-schema-and-replay-publication--pass-2-2026-12-25) removes the final normal/build Index root, with 61 Social Graph and 8 native Index tests and strict layout passing. [Selected Iggy poison owner guard](../../crates/modules/rustok-social-graph/docs/implementation-plan.md#selected-iggy-poison-owner-guard-2027-01-01): direct portable borrowed transaction guard, host-composed receipt store. [Selected reverse physical source fence](../../crates/modules/rustok-social-graph/docs/implementation-plan.md#selected-reverse-physical-source-fence-2027-01-01): both positive projection and owner claim consume selected exact reverse fence. [Selected per-group receipt authority](../../crates/modules/rustok-social-graph/docs/implementation-plan.md#selected-per-group-receipt-authority-2027-01-01): bound group history, pending and boundary checks, selected owner settlement adapters, host-composed operator CLI. Broker/independent deployment evidence remains separate. |
| [`tasks`](../../crates/modules/rustok-tasks/docs/implementation-plan.md) | [`TasksSearchProjectionSource`](../../crates/modules/rustok-tasks/src/integrations/mod.rs) | — | **P** search | No package | Empty source | Decide whether task records may enter public Search. Verify the approved scope or exclusion. |
| [`tax`](../../crates/modules/rustok-tax/docs/implementation-plan.md) [ports](../../crates/modules/rustok-tax/ports/Cargo.toml) | [`TaxCalculationPort`](../../crates/modules/rustok-tax/ports/src/lib.rs) | — | — | Pass | Native tests | Portable Tax calculation/request/result validation; Cart selects the owner port, fails closed and rolls back. 133 scoped tests including two host cases. Embedded Commerce compatibility explicitly composes native Tax. |
| [`taxonomy`](../../crates/modules/rustok-taxonomy/docs/implementation-plan.md) [ports](../../crates/modules/rustok-taxonomy/ports/Cargo.toml) | [`EmbeddedTaxonomyOwnerPort`](../../crates/modules/rustok-taxonomy/src/embedded_owner.rs) | events | **P** flex, search | Pass | Partial | [Product path](#product-and-groups--taxonomy): portable locale fallback and embedded SQLite tag transactions verified. Groups scope and direct tag-port reuse/rollback are verified on SQLite; cross-path tag locking is verified on PostgreSQL. Embedded Category hierarchy contention passed on PostgreSQL, and the focused host factory test passed. Independent and remote evidence remains separate. [Flex CodeGraph inventory](../../crates/modules/flex/docs/implementation-plan.md#cross-owner-flex-inventory--2026-12-24-codegraph-investigation): selected native Category identity/revision and generic Flex values/cleanup now cover global, Product leaf and Blog module deletes; both generic global and module term deletion refuse Category. SQLite/PostgreSQL rollback and tombstone scenarios passed. Taxonomy declares its selected Flex donor via flex-ports. Translation reads/locks use selected Taxonomy revision; shared definition/Tenant authority remains open. [Channel-owned SEO route languages](../../crates/modules/rustok-taxonomy/docs/implementation-plan.md#channel-owned-seo-public-route-language-selection-2027-01-01): exact translation projection, route-key ambiguity fence and disabled alternate filtering; 53 Taxonomy tests passed. |
| [`workflow`](../../crates/modules/rustok-workflow/docs/implementation-plan.md) [ports](../../crates/modules/rustok-workflow/ports/Cargo.toml) | [`ScenarioPort`](../../crates/modules/rustok-workflow/ports/src/lib.rs) | — | — | Blocked | Review | Isolate native factory dependencies. Verify trigger replay and native process execution without Automation. |

#### Digital Case

| Module and plan | Example boundary | Requires | Imports | Layout | Review status | Next check |
| --- | --- | --- | --- | --- | --- | --- |
| [`digital_key`](../../crates/modules/rustok-digital-key/docs/implementation-plan.md) | [`DocumentPostingProvider`](../../crates/modules/rustok-digital-key/src/integrations/mod.rs) | — | **P** accounting | No package | [Pilot](#first-command-through-the-selected-provider) | Pilot covers receipt and issue posting. Verify inventory without Accounting and revoke journal access. |
| [`digiseller_connector`](../../crates/modules/rustok-digiseller-connector/docs/implementation-plan.md) | [`StockGateway`](../../crates/modules/rustok-digiseller-connector/src/stock.rs) | digital_key | — | No package | Review | Verify the Digital Keys package requirement and reject callbacks after disable. |

#### Marketplace

| Module and plan | Example boundary | Requires | Imports | Layout | Review status | Next check |
| --- | --- | --- | --- | --- | --- | --- |
| [`marketplace`](../../crates/modules/rustok-marketplace/docs/implementation-plan.md) [ports](../../crates/modules/rustok-marketplace/ports/Cargo.toml) | [`MarketplaceFinancialCommandPort`](../../crates/modules/rustok-marketplace/ports/src/ports.rs) | marketplace_allocation, marketplace_balance, marketplace_commission, marketplace_listing, marketplace_payout, marketplace_seller | **P** marketplace_allocation, marketplace_balance, marketplace_commission, marketplace_listing, marketplace_payout, marketplace_seller | Pass | Native tests | Allocation, Commission, Seller and Listing directories consume pure selected contracts; Balance now validates exact assessment posting evidence; Payout selected public read projection is validated; no foreign owner-runtime imports remain; Published root command provider with standard PortError, selected by host composition. Exact reversal evidence is verified at Balance, Marketplace and Commerce; separate deployment and partial failure recovery remain distinct. |
| [`marketplace_seller`](../../crates/modules/rustok-marketplace-seller/docs/implementation-plan.md) [ports](../../crates/modules/rustok-marketplace-seller/ports/Cargo.toml) | [`MarketplaceSellerReadPort`](../../crates/modules/rustok-marketplace-seller/ports/src/ports.rs) | events | — | Pass | Partial | Seller DTO/read/command/operational/native revision contracts published. Listing, Marketplace root and SSR select portable bindings. Native proof stays within the caller transaction; 149 regular Rust + 3 PostgreSQL cases, 5 tool tests, 225 source cases and 5 Rust source guards; full opt-in Marketplace server/SSR compile. No remote transaction or buyer serving cutover. |
| [`marketplace_listing`](../../crates/modules/rustok-marketplace-listing/docs/implementation-plan.md) [ports](../../crates/modules/rustok-marketplace-listing/ports/Cargo.toml) | [Buyer offer source](../../crates/modules/rustok-marketplace-listing/src/buyer_offer_source.rs) | marketplace_seller, product | **P** marketplace_seller, product | Pass | Native tests | [Listing → Index](#marketplace-listing--index) verified for explicit publication and two-store shadow comparisons. Serving and other Listing capabilities remain separate. [Product CodeGraph inventory](../../crates/modules/rustok-product/docs/implementation-plan.md#cross-owner-public-contract-inventory--2026-12-23-codegraph-audit): selected exact SKU identity covers draft creation; separate selected publication observation covers fresh activation and administrative eligibility. Product withdrawal/deletion makes retained offers ineligible on fresh reads without modifying seller approval or historical receipts. No Product runtime dependency, remote lock or new buyer serving route. Actual PostgreSQL 16.13 Product withdrawal/deletion, Listing receipt replay and competing owner row lock, Marketplace/Index comparison and buyer scope passed; 555 Rust cases, 207 source checks, Listing opt-in server/SSR compiled. External publication provider/gRPC transport remains separate. Seller runtime import removed; selected native Seller revision proof is explicitly passed to Listing/Index composition. Missing/substituted/overflow proof rejected on the real two-store regression; no Seller runtime in Listing normal/build graph. Read/command and buyer matching contracts published; Distribution explicitly selects the transaction-generic Listing observation port and validates returned scope/identities. Marketplace root and Listing Admin SSR import the portable package. 138 Rust cases (3 real PostgreSQL), 54 source mutation cases, 5 Rust source guards, strict FBA, locked Cargo graph verification and the full Marketplace server/SSR cargo check passed. No remote locks or serving route. |
| [`marketplace_allocation`](../../crates/modules/rustok-marketplace-allocation/docs/implementation-plan.md) [ports](../../crates/modules/rustok-marketplace-allocation/ports/Cargo.toml) | [`MarketplaceAllocationCommandPort`](../../crates/modules/rustok-marketplace-allocation/ports/src/ports.rs) | marketplace_listing, marketplace_seller, order | — | Pass | Native tests | Pure read/command DTOs and selected runtime; no Allocation root in Commission, Balance, Marketplace or Commerce normal/build graphs. HTTP/GraphQL checkout share host-selected financial participants; Commission rejects repeated line, substituted tenant, nil identity and invalid economics before its receipt. 106 scoped Rust cases (including Allocation concurrent receipt and mounted checkout rollback/retry on real PostgreSQL 16.13), 70 source mutation cases, strict FBA, locked graph verification and full financial Marketplace server/SSR cargo check passed. |
| [`marketplace_commission`](../../crates/modules/rustok-marketplace-commission/docs/implementation-plan.md) [ports](../../crates/modules/rustok-marketplace-commission/ports/Cargo.toml) | [`MarketplaceCommissionCommandPort`](../../crates/modules/rustok-marketplace-commission/ports/src/ports.rs) | marketplace_allocation | **P** marketplace_allocation | Pass | Native tests | Published read/command, selected runtime and exact assessment validation; Commission remains sole rule owner and receipt replay precedes provider IO. Balance, Marketplace and Commerce no longer import Commission runtime, and validate exact tenant, order, line, allocation and checked aggregate amounts before financial effects. 104 scoped Rust cases including two real PostgreSQL cases, 94 source mutation cases, strict FBA/locked graph checks and full financial Marketplace server/SSR cargo check passed. |
| [`marketplace_balance`](../../crates/modules/rustok-marketplace-balance/docs/implementation-plan.md) [ports](../../crates/modules/rustok-marketplace-balance/ports/Cargo.toml) | [`MarketplaceLedgerCommandPort`](../../crates/modules/rustok-marketplace-balance/ports/src/ports.rs) | accounting, marketplace_commission | **P** accounting, marketplace_commission | Pass | Native tests | No native Allocation construction; selected pure Commission reader and canonical assessment batch validation. Portable read/command pair selected at host; exact per-assessment posting verification before receipt admission and on response. Actual Accounting journal/read/storno contract is now portable, no foreign owner-runtime import. The explicit bridge validates exact journal response and rejects partial corrections as full storno; reconciliation and dispatch remain separate. |
| [`marketplace_payout`](../../crates/modules/rustok-marketplace-payout/docs/implementation-plan.md) [ports](../../crates/modules/rustok-marketplace-payout/ports/Cargo.toml) | [`MarketplacePayoutCommandPort`](../../crates/modules/rustok-marketplace-payout/ports/src/ports.rs) | marketplace_balance | **P** marketplace_balance | Pass | Native tests | Consumes bounded exact Balance ID selection; validates every returned identity, forbids extras/duplicates/foreign or missing entries, atomically assigns each entry once and verifies receipt replay without provider read. Scheduling is not a hold; authoritative available-bucket admission remains a separate Balance lifecycle step before dispatch. |

#### Outside reviewed profiles

| Module and plan | Example boundary | Requires | Imports | Layout | Review status | Next check |
| --- | --- | --- | --- | --- | --- | --- |
| [`security`](../../crates/modules/rustok-security/docs/implementation-plan.md) | [`RateLimiterPort`](../../crates/modules/rustok-security/src/ports.rs) | cache, events | **P** search | No package | Unselected | Separate native admission feature retains non-evictable quota and lockout authority without Cache root or Moka in that feature. Identify the first admitted profile and verify enforcement before claiming activation. |

#### Contract package layout checks

After Order localized storage cutover the historical layout baseline was 33/38.
A new targeted structural inventory at `1b630db65b` plus the Channel native
contract worktree checked all 39 linked nested ports packages among 70 rows
using the existing `xtask module lint <slug> --fba` binary: 34 passed, five
reported first blockers, and 31 rows have no linked/nested ports package.
Includes Workflow, previously separately maintained. Product's newly observed
first failure is a Flex dev-fixture reference checked by the historical DDL
source guard; its standalone Events runtime dependency remains a separate
known blocker. No deployment profile was selected or changed by the lint.
This is a structural inventory, not verified operation or second-round coverage.
Recheck after each repair. After the Newsletter native registration split on
base `40f0b56582` plus its worktree, the same 39 checks report **35 pass and
four first blockers** (Product, Search, Social Graph and Workflow). The Search
native split on base `3f88016b46` plus its worktree now reports **36/39 pass**;
remaining first blockers are Product, Social Graph and the separate Workflow
owner. The Product false positive from its path-linked `#[cfg(test)]` Flex
fixture is now correctly classified by the exact compile-enforced inner
`#![cfg(test)]` file attribute; 8 xtask guard tests and Product `--tests`
check passed. The next genuine Product lint error is its standalone Events
runtime dependency; the production DDL-only rule is unchanged. The Events native
publisher cutover on base `c729990154` plus its worktree now reports **37/39**
layout passes, leaving Social Graph and the separate Workflow owner. The three Search native traits (`SearchProjectionSource`,
`SearchConsistencyReadPort`, `SearchProjectionSourceFactory`) are reclassified
out of the portable package rather than deleted: 154 public traits remain in
the 39 ports packages, with these three in the native bridge. The selected Index mutation and structured-read contracts
add two portable traits (156); the selected schema/replay registrar is a typed
function capability. A fresh run on base `0fd1a02159` plus the Social Graph
publication worktree reports **38/39** layout passes; Workflow remains the
only first layout failure. Publishing the actual Content canonical route
provider increases the inventory to **40** nested packages with **39** layout
passes and 30 rows without a linked nested package. The Page Builder public
contract packaging pass adds the 41st package; its targeted strict FBA layout
passed, bringing the carried-forward inventory to 40 passes and 29 without a
linked package (the other owners were not rerun in this slice). The targeted
Notifications FBA lint on base `6327825630` passes for the 42nd nested
package: carried-forward inventory 41 passes, one Workflow blocker and
28 owners without a linked package. The targeted Moderation lint passes on
the same base for the 43rd package: 42 carried-forward layout passes,
one Workflow blocker and 27 owners without a linked package.

| Current result | Owners | Next action |
| --- | --- | --- |
| Pass (42) | accounting, auth, blog, brand, cache, cart, channel, comments, content, customer, email, flex, fulfillment, index, inventory, marketplace, marketplace_allocation, marketplace_balance, marketplace_commission, marketplace_listing, marketplace_payout, marketplace_seller, media, moderation, newsletter, notifications, order, page_builder, payment, pricing, product, product_bundles, product_relations, profiles, rbac, reactions, region, search, social_graph, tax, taxonomy, tenant | Retain actual selected-provider tests and classify remaining incoming/outgoing operations; layout alone is not deployment evidence. |
| Runtime API feature in ports (1) | Workflow | Separate embedded registration and factory dependencies from portable contracts. |
| No linked/nested package (27) | See module rows | Check actual consumers before publishing; no empty contract packages. |


At `d122cbaf6b`, a fresh `xtask module lint <slug> --fba` run passed for
**4 of 21** owners with nested contract packages. The [layout check](../../xtask/src/fba_layout.rs)
stops on the first failure for each owner. The 48 owners without a nested
package need operation review before deciding whether to publish a contract.
The lint resolves owners from `modules.toml`. Treat an unknown slug from
another profile as missing tool coverage and inspect its manifest separately.

| First result | Owners | Next action |
| --- | --- | --- |
| Passed (4) | Accounting, Cache, Email, Index | Verify the actual binding and consumer cases separately. |
| Root depends on another owner's runtime (7) | Blog → Channel, Cart → Fulfillment, Inventory → Product, Order → Flex, Pricing → Channel, Product → Flex, Profiles → Social Graph | Trace selected features and transaction participants. Move provider selection to composition and retain required consistency on the published path. |
| Own ports dependency is optional (6) | Customer, Flex, Fulfillment, Media, Payment, Taxonomy | Check the base build and the reduced owner feature set before making the portable dependency unconditional. |
| Storage dependency in a ports manifest (3) | Channel, Search, RBAC | Review Channel's `embedded-write` and Search's `embedded` adapters separately from the RBAC development dependency on `sea-orm-migration`. Keep storage-specific code and tests with the implementation. |
| Runtime API feature in the ports package (1) | Newsletter | Separate embedded registration from the portable campaign contract. |

**Local contract layout refresh, 2026-12-22.** The same 4/21 baseline
was reproduced on `83bfd9dbe7`. RBAC's registration tests exercise the
native module registry and belong to the owner test target; removing the
direct migration dev-dependency from `rustok-rbac-ports` makes RBAC the
fifth passing layout. The base portable wire and native-key tests passed
4/4 without Core, owner runtime or storage drivers in the normal/build
tree. All three native registry integration tests passed in the owner
package. All 21 base and six gRPC-client resolved dependency trees passed
the exclusion check again. Neither this change nor a green layout certifies
full runtime behavior. A second refresh established that the six optional
own-port declarations above are explicit migration-only splits, not missing
implementation dependencies. All six normal owner trees activate their own
ports, and all six `--no-default-features --features migrations` trees omit
it (12/12). The layout check now requires strong activation across default
and each declared implementation profile, while accepting the separate
schema-only profile. Four scoped lint tests passed, including rejection of
missing and weak activation and an invalid service or migration profile.
That layout refresh passed **11/21**. The remaining ten first failures are
the seven cross-owner runtime dependencies and the Channel, Search and
Newsletter embedded runtime/storage declarations. These still require
owner-boundary review; none is reclassified as verified runtime behavior.
The newly published Social Graph privacy package is the twenty-second owner
ports package. Profiles no longer links the Social Graph runtime in normal
or build dependencies, and the subsequent Taxonomy binding removes its remaining direct runtime
import. Profiles subsequently separates the native mention recheck from its
portable package and passes strict FBA layout. Taxonomy retains its storage-free
ports and passes strict layout. This does not certify whole-module remote
execution. The reviewed 22-package static layout check now passes **12/22**
(excluding the separate Workflow/Automation work). Social Graph’s first layout
finding remains its Events module runtime. The other first findings are Blog
and Pricing → Channel, Cart → Fulfillment, Inventory → Product, Order and
Product → Flex, Channel and Search portable storage dependencies, and the
Newsletter runtime API feature.

The scoped privacy binding passed 26 tests: one portable, two Social Graph
owner SQLite tests, seventeen Profiles SQLite tests and six server cases.
The consumer test uses a separate real Social Graph database and checks follow
revocation; missing, duplicate or foreign provider evidence cannot grant access.
The native Profiles SSR feature compiled. This is embedded/selected-provider
acceptance only, not independent packaging, a remote transport or deployment.

The selected Profiles → Taxonomy tag binding passed 53 focused tests: seven
Taxonomy owner reads, 38 Profiles SQLite cases (including missing-provider
rollback and per-profile locale fallback), two real server selection/round-trip
cases, and six prior server policy regressions. Native SSR and CLI content
composition compile. The new vocabulary read is portable; transactional writes
remain co-located via the existing Taxonomy embedded owner and Distribution.
No independent deployment or full-module migration is claimed.

The Forum → Profiles mention binding passed 38 focused tests (8 Profiles,
17 Forum and 13 server). The public identity read and the native recheck are
separate; Distribution forwards the caller transaction without a pool fallback.
The actual GraphQL handle endpoint hides a private tagged profile even with
Taxonomy absent, and the server adapter checks real owner visibility and tenant
scope. Profiles ports are storage-free and strict layout passes. Profiles
storefront, Forum storefront and Forum admin SSR all compile. This does not
claim remote transaction or whole-Forum acceptance.

Pricing → Channel native composition passed 206 scoped tests (95 Pricing,
14 owner-port, one server composition, and 96 Commerce pricing). Native Pricing
Admin and Storefront, Cart and Product Storefront SSR compile; the existing
Pricing standalone service feature compiled at that checkpoint. The normal native
Pricing feature directly consumed only Channel ports. The later standalone
cutover removes the service-only root dependency; native reference participants
and independent deployment remain distinct. A malformed historical amount now refuses the entire batch
before any event publication. No remote Channel replacement is claimed.

These are structural findings. A client graph can exclude an optional
dependency while the manifest still declares it. For example, the
[Channel manifest](../../crates/modules/rustok-channel/ports/Cargo.toml)
admits SeaORM through `embedded-write`. The base and `grpc-client`
checks below do not enable that feature. Rerun both checks after each
repair and record the next finding, if any, in the owner plan.

#### Public trait discovery and CodeGraph blind spots (2026-12-25)

On base `1b630db65b` with the Channel generic-contract worktree, after
CodeGraph's interrupted reference resolution completed (11,578 files,
1,067,230 edges), enumerate the 157 distinct `pub trait` declarations under
the 39 linked `ports/src` packages. Exact defining-file `codegraph callers`
(`--limit 500`) and `implementations` queries resolved all 157 definitions;
119 had reported caller/reference files outside their owner, 364 direct
implementor edges were reported, and 38 had zero reported implementors.
A second implementation-query pass reproduced the counts. Independent source
search across 1,048 Rust files referencing the trait names found 526
candidate `impl` occurrences, at least one for every trait, and 102 traits
whose implementation counts differed from the graph. These are lexical source
candidates (including tests and generic implementations), not a compiler
or operation census. Do not interpret zero graph edges as absence of an
implementation; confirm the actual definition, profile, binding, caller,
authority and behavior in each owner record. The four generic Channel
contracts explicitly demonstrate the parser limitation.

The 38 zero-edge traits are immediate manual trace priorities (numbers are
source implementation candidates; 21 have external references in the graph):

| Owner | Trait(s) and candidate counts |
| --- | --- |
| Flex | `FlexAttachedValuesTransactionPort` (4), `FlexGenericAttachedValuesTransactionPort` (1), `FlexGenericDonorAdmissionPort` (1), `FlexGenericSchemaTransactionPort` (2) |
| Accounting | `AccountingDocumentAnnotationsPort` (1) |
| Blog | `BlogPublishedPostReadPort` (1) |
| Brand | `BrandReferenceReadPort` (2), `BrandCatalogReadPort` (1), `BrandCatalogWritePort` (1) |
| Cache | `PublicRecordCachePort` (1) |
| Channel | `ChannelWriteReferencePort` (4), `ChannelLocalePrefixReadPort` (1), `ChannelReferenceReadPort` (2), `ChannelActiveIdentityTransactionReadPort` (2), `ChannelIndexIdentityTransactionReadPort` (1) |
| Marketplace Allocation | `MarketplaceAllocationCommandPort` (1) |
| Marketplace Listing | `MarketplaceListingPorts` (1), `MarketplaceBuyerOfferSourcePort` (2) |
| Marketplace Payout | `MarketplacePayoutCommandPort` (1) |
| Marketplace Seller | `MarketplaceSellerOperationalReadPort` (1), `MarketplaceSellerBuyerRevisionPort` (2), `MarketplaceSellerCommandPort` (1) |
| Media | `LocalizedMediaImportPort` (1), `MediaAdminPort` (1), `MediaOwnReadyImageReadPort` (1) |
| Pricing | `PriceListOwnerPort` (1) |
| Product | `ProductTaxonomyPort` (5), `ProductNamedSearchReadPort` (1), `ProductMediaMaintenancePort` (1), `ProductCatalogSchemaReadPort` (1), `ProductCatalogSchemaWritePort` (1), `StorefrontProductListQueryInputExt` (1), `AdminProductListQueryInputExt` (1) |
| Region | `RegionTaxPolicyReadPort` (1) |
| Taxonomy | `TaxonomyCategoryDeleteCleanupPort` (6), `TaxonomyCategoryRevisionPort` (1) |
| Tenant | `TenantLocalePolicyTransactionPort` (1) |
| Workflow | `ProcessPort` (1) |

A concrete-type follow-up on the 38 zero-edge traits queried `callers`
for all 59 source implementation candidates. All 59 symbol queries resolved
at least one definition, 46 returned nonempty reverse references, 22 required
an unqualified fallback because the type definition was in a different file,
and three remained ambiguous. These are candidate reverse links, not proof
of a particular runtime binding. The next operation review must correlate
all ambiguous references with the host registration and actual selected type.

A separate locked offline `cargo metadata --no-deps --format-version 1`
pass resolved all 70 owner manifests: 89 distinct declared portable-owner
port pairs and 33 foreign runtime pairs from 16 owners (Modules, Auth,
Events, Translation, AI, Alloy, Automation, Commerce, Forum, Groups,
Messenger, Pages, Product, SEO, Social Graph and Security). Counts exclude
dev dependencies and include optional normal/build declarations; they are
not evidence that a feature is active or a declaration is an illicit bypass.
The actual operations, migration-only exceptions and composition roots must
be classified separately with selected features. After the selected Automation → Tenant and
Translation → Tenant cutovers, the same locked metadata counting algorithm
(excluding each owner's own port package and dev dependencies) reports 91
portable foreign-owner pairs and 31 runtime pairs from 14 owners. The remaining
pairs are still declarations to classify, not 31 proven runtime violations. The
post-Search-split locked metadata on `cc62ee37ac` repeats 70 owners, 39 ports
packages, 91 portable and 31 foreign runtime pairs from 14 owners. The native
Events publisher cutover removes the Product and Modules owner-runtime
declarations: 91 portable and 29 foreign runtime pairs from 13 owners. The Social Graph
consumer/Outbox cutover and portable Index DTO import now give 92 portable
and 27 foreign runtime pairs from the same 13 owners. The subsequent selected
Index mutation, structured read and schema/replay publication cutovers remove
Social Graph’s final runtime root: the same locked metadata algorithm now
reports **92 portable and 26 runtime declaration pairs from 12 owners**. The
Social Graph normal/build tree has no foreign runtime owner. The SEO selected
Tenant read further changes this to **93 portable and 25 runtime declarations**
from the same 12 owners; SEO initially retained Cache and Content roots. The
published Content canonical route package removes the latter and adds one
portable pair: **94 portable and 24 runtime declarations** from 12 owners.
At that checkpoint Storefront's direct Content edge was gone, but Pages and
Pages Storefront still brought Content transitively. The later Pages lifecycle
DTO cutover removes that path: the locked Pages + SSR Storefront normal/build
tree now contains no `rustok-content` runtime crate. The Cache-owned native
local value and admission split removes SEO and Security’s last declared
foreign runtime roots: **94 portable and 22 runtime declaration pairs from
10 owners**. Native capability declarations are classified separately. The Pages lifecycle DTO source cutover removes one further owner-root pair: the locked declaration inventory reports **94 portable and 21 root pairs**. The subsequent Pages admin locale-policy cutover adds the existing Tenant portable contract to the Pages owner manifest: **95 portable and 21 root pairs**. The subsequent receipt-bound Pages → Channel command cutover moves Channel to a dev-only fixture dependency: **95 portable and 20 root pairs**. The subsequent neutral locale/tenant context and exact Modules grant cutovers on base `918ce55e27` remove six foreign portable pairs, one owner-root pair (Pages → Tenant) and one Commerce package requirement: **89 portable and 19 root pairs**. These are verified declaration counts, not behavioral acceptance; the current builder grant/transaction packet passed 940 scoped tests, 67 ignored; remaining PostgreSQL/deployment and other simultaneous locale cuts are distinct acceptance gates. The Pages installation requirement and other serving edges remain open.

On base `40f0b56582` plus the Newsletter split, a separate second structural
CodeGraph pass ran against a fully resolved 11,596-file / 1,070,469-edge graph.
All 157 public trait definitions were traced again: 119 have non-owner caller
files, 367 direct implementor edges and the same 38 zero-edge traits.
`Activity` required explicit discrimination between the trait and same-file enum
member; its trait has one owner caller and one direct test implementor. An
independent lexical `impl ... Trait ... for` search over `crates`, `apps` and
`xtask` found 832 Rust files mentioning the trait names, 533 candidates, all
157 nonzero, and 103 count mismatches (including the two lexical Activity
candidates). This broader lexical matcher is not directly comparable to the
first pass's candidate count. The refreshed Newsletter trace additionally
misresolves one generic `build` method to Distribution; the actual source
registry and typed factory call establish the correct owner. Structural graph
coverage is repeated, but generic and dynamic bindings require source, selected
feature and integration tests before an individual operation can close.

After the Social Graph selected Index source publication, two additional
complete structural CodeGraph runs on the up-to-date graph used an explicit
file filter and exact trait-kind matching for every definition in the 39
portable packages. Both independently resolved **156/156** trait definitions,
**328** direct implementation edges, **39** zero-edge traits and **118**
traits with non-owner caller files. The counts are identical across these
two runs. They are not directly comparable to the earlier unqualified 157
trait inventory (three Search native traits moved out, two Index portable
traits were added, and exact file filtering avoids ambiguous definitions).
The Index mutation transaction trait has zero graph edges despite its
compiled owner implementation and tested real caller; the generic Arc source
implementation and typed publication registrar lookup also require source
inspection. The selected Distribution source publication test (1/1), Social
Graph (61/61), Index factory tests (8/8), selected server and all-targets
checks corroborate the actual Social Graph operation paths.

After publishing the nested Content canonical-route package, two additional
exact-file CodeGraph inventory runs resolved all **157/157** definitions across
the 40 portable packages, with identical **331** direct implementation edges,
**39** zero-edge traits and **119** traits with non-owner caller files. The
canonical-route trait has two direct implementations (one real owner bridge
and one test fake); its response validator has four production call sites
(owner, SEO, GraphQL, storefront) and one test. As before, generic
runtime-extension lookups must be checked in source: the portable shared
resolver is retrieved by both SEO and storefront even where the graph counts
only its imported type or host instantiation.

This is preliminary discovery, not completion of the first-pass guarantees
or mandatory second-round owner review. Source registry/host dynamic
bindings, SQL, foreign lifecycle and asynchronous paths still require
operation-specific traces, including the 31 owners without nested ports.

#### How to measure progress

The historical [Distribution queue](../modules/module-presets-plan.md#migration-queue)
had **1 of 9** binding entries checked at the original baseline. That check covers
the Digital Keys → Accounting embedded posting pilot, not full Digital Case
acceptance. One owner can participate in several
bindings. Counting its row as complete would overstate migration progress.

Use the [Stage A record](#31-required-record) in the linked owner plan for
every operation. Record the consumer, provider, direction, profile, remaining
violations, test command, result and revision. Link verified cases from
the row, keep any remaining gap visible and update the [binding queue](../modules/module-presets-plan.md#migration-queue)
when applicable. For migration coverage count each provider, operation,
consumer and claimed profile combination once, including optional calls
and asynchronous effects. Count provider contract tests once per operation,
supported version and profile. Link each consumer to the common result
and its own binding test. For example, the same provider test can support
two callers. If only one caller has passed, binding coverage is 1/2.

| Measure | Numerator or count | Target |
| --- | --- | ---: |
| Inventory coverage | Unique rows / tracked native package manifests | 70/70 listed, maintain 100% of scope |
| Owner review | Owners with all incoming and outgoing paths classified and evidenced / all inventoried owners | 100% |
| Contract migration | Verified consumer paths through published contracts / all inventoried cross-owner paths in scope | 100% |
| Contract guarantee conformance (pass 1) | Reviewed operation/profile records meeting the applicable uniform-standard dimensions / inventoried records in scope | 100% |
| Second-round CodeGraph coverage (pass 2) | Owners re-traced in both directions on a current complete graph, independently cross-checked and all required discoveries repaired and evidenced / all owners in scope | 100%; no unclassified or unresolved required findings |
| Structure and style convergence (pass 2) | Reviewed published contract packages and operation records matching the final common layout, naming, API and evidence conventions / applicable records in scope | 100%; no unexplained deviation |
| Private access | Confirmed unauthorized reads or writes against another owner's tables, repositories or storage | 0 |
| Implementation coupling | Confirmed unjustified dependencies on foreign implementations after feature and binding review | 0 |
| Undeclared requirements | Mandatory runtime prerequisites missing from the applicable owner or composition contract | 0 |
| Activation cycles | Cycles in required activation dependencies per supported composition | 0 |
| Contract tests | Operation, version and profile combinations passing applicable success, denial, failure and recovery cases / all supported combinations in scope | 100% |
| Optional integrations | Bindings with verified absence, withdrawal, tenant isolation and re-enable behavior / optional bindings in scope | 100% |
| Independent extensions | Supported extension points passing the [independent supplier procedure](../backend/module-backend-verification.md#external-contract-evidence) / points promised to independent suppliers in that profile | 100% |

See the [current layout results](#contract-package-layout-checks).
Only inventory coverage is complete by enumeration. Other platform totals
remain unmeasured until owner records establish their denominators and
findings. Report passed, failed, skipped and unknown counts separately.
A skipped or unverified requirement stays open. Use *not applicable* only
with an owner rationale, including when a denominator is empty. A module
with no outbound service can close review with evidence for its actual
consumer paths. No empty ports package is required.

Before reporting a zero, state which owners, profiles and paths were
examined and which remain unchecked. Keep unresolved cases visible even
when no violation was confirmed. Reopen affected results after a change
to the contract, implementation, binding or policy. A historical result
retains its revision. Recalculate totals against the current scope.

#### Refreshing the inventory

Run `python3 scripts/architecture_dependency_guard.py --fba-contract-inventory`
for the current full JSON projection. It uses locked offline Cargo metadata,
exact workspace package paths, all local composition files and owner manifests
present in the checkout (including newly generated source). The totals count
unique consumer/provider pairs per package kind; qualifiers preserve optional,
build and target-specific declarations. It rejects duplicate or unmatched
native identities and missing canonical ports workspace members. It does not
infer runtime readiness, selected feature graphs or enforcement. See the [full inventory](#public-contract-migration-by-module) and
[strict layout results](#contract-package-layout-checks). The December
22 run reproduced the 69-owner, 21-port, 44 portable-edge and 76 runtime-edge
baseline. In the actual freshly generated localized dual-owner workspace it
reported 70 owners, 48 portable edges and still 76 runtime edges: the new
owner consumed Cache, Channel, Index and Search through their ports only.
Three focused inventory regressions passed. A second fresh headless embedded
RecordPort scaffold had its own nested ports workspace package, increasing
the fixture inventory to 71 owners and 22 ports with no new cross-owner
runtime edge. Both CLI alias previews matched, module and FBA lint passed,
and all four owner tests passed; its base ports tree excludes the owner,
Core, drivers and gRPC. These remain in-repository scaffold proofs, not
independent package acceptance.

1. Enumerate tracked `crates/modules/*/rustok-module.toml` files. Match
   unique slugs, paths and Cargo packages against tracked root
   `modules*.toml` profiles and `modules.toml.example`. List unmatched
   packages explicitly. The [registry](../modules/registry.md#infrastructure-and-capability-crates)
   covers support crates, hosts and composition adapters. Trace those
   dependencies in owner records and the [baseline matrix](#baseline-matrix).
2. Run `cargo metadata --locked --no-deps --format-version 1`. From each
   owner root, match normal and build dependencies to other owner roots
   and their nested ports packages. Include optional and target-specific
   declarations. Deduplicate by consumer, provider and package kind.
   Exclude self and development dependencies. Group counts by consumer.
3. Cross-check `python3 scripts/architecture_dependency_guard.py --fba-inventory`.
   It limits **both** ends to stock owners (59 pairs from 24 consumers at
   this snapshot). The full package inventory has 76 root pairs from 29
   consumers. Inspect the selected Cargo tree and host before classifying
   any pair. Preserve [authorized Index snapshots](../../DECISIONS/2026-11-08-distribution-index-owner-read-contracts.md)
   and documented transaction boundaries.
4. Repeat the [layout checks](#contract-package-layout-checks) with
   `cargo xtask module lint <slug> --fba` and inspect
   the resolved [client dependency trees](../backend/module-backend-verification.md#fba-evidence)
   separately. At this snapshot all 21 base trees and the six available
   `grpc-client` trees (Channel, Flex, Media, Pricing, Product, Taxonomy)
   excluded the 69 owner roots, `rustok-server`, `rustok-distribution`,
   `rustok-runtime`, `rustok-core`, `sea-orm`, `sqlx`, `sqlx-core`,
   `diesel`, `postgres`, `tokio-postgres`, `rusqlite` and `libsqlite3-sys`.
   This was a local Cargo graph check with
   `--locked --offline --no-default-features -e normal,build`. Check each
   selected build for additional features and actual execution separately.
5. Refresh rows and counts together when packages, profiles or dependencies
   change. Run `python3 scripts/architecture_dependency_guard.py --check-fba-contract-table`
   to reject stale reviewed rows and scope totals against locked metadata.
   Rerun strict layout and record scoped test evidence separately. Check each
   example against its owner and keep runtime results tied to the tested revision. Use the [acceptance scenarios](#acceptance-scenarios)
   for deployment and supplier claims.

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
| Events, Outbox and Iggy | [Typed contracts](../../crates/libs/rustok-events/src/contract.rs), [delivery profiles](../../crates/modules/rustok-events-module/embedded/src/profile.rs), [guest publication](../../crates/modules/rustok-modules/src/capability_events.rs) | A guest event uses the existing envelope. Independently registering a typed family needs an owner design preserving schema digests, wire IDs, validation, retry, poison handling and replay. Verify both supported delivery profiles and separate publication from completion. |
| Search | [Source registration](../../crates/modules/rustok-search/embedded/src/lib.rs), [trusted ports](../../crates/modules/rustok-search/src/ports.rs), [Search plan](../../crates/modules/rustok-search/docs/implementation-plan.md) | Native registration includes database-aware wiring. Define the portable subset only for a real consumer. Test audience, channel, withdrawal and publication freshness through the public path. Raw admin ports cannot serve it. |
| Index | [Native source contract](../../crates/modules/rustok-index/ports/README.md), [fixture](../../crates/modules/rustok-index/tests/native_source_contract.rs) | Prove a separate supplier can both publish and consume an admitted operation without private dependencies. Test a shared SQL snapshot separately from independent stores. |
| Cache and Storage | [Cache backend](../../crates/modules/rustok-cache/ports/src/lib.rs), [object storage](../../crates/utils/rustok-storage/README.md) | Test generation changes during a load, backend loss and unsupported CAS. Verify owner key isolation and restore. No privileged storage client in a guest. |
| Package trust and execution | [Modules](../../crates/modules/rustok-modules/src/trust.rs), [verification worker](../../crates/workers/rustok-verification-worker/src/lib.rs), [WIT](../../crates/utils/rustok-module-sdk/wit/module-runtime.wit), [host routes](../../apps/server/src/services/artifact_runtime.rs) | Trace the exact artifact digest from verification to serving. Reject tampering, unsupported imports, stale grants and resource overruns. Verify revoked work cannot restart under the wrong tenant. |
| Identity and recovery | [Migrations](../../crates/utils/rustok-migrations/README.md), [data restore](../../DECISIONS/2026-07-22-artifact-data-snapshot-restore.md), [physical identity](../../DECISIONS/2026-12-08-module-physical-object-identity.md) | Exercise ordered migration and safe refusal. Restore a compatible owner namespace and revision, reject a same-slug replacement and prove object, policy and event continuity. |
| Settings, localization, jobs and clients | [Settings](../architecture/settings.md), [i18n](../architecture/i18n.md), [artifact contributions](../../crates/modules/rustok-modules/ports/src/artifact.rs), [host and package rules](../UI/module-package-architecture.md) | Identify which profiles support each contribution. Prove job registration, lease loss and drain where claimed. Trace an API action through its mounted UI, localize UI and domain content separately, remove the action after revocation. |

### Baseline verification gaps

Four checks failed at `0e96b056d176`. At `d122cbaf6b` the
[Blog FBA](../../scripts/verify/verify-blog-fba.mjs) and
[frontend host FFA](../../scripts/verify/verify-frontend-host-ffa-contract.mjs)
source checks passed. Mounted UI and runtime results still need their own
evidence. The following two failures reproduced, including the manifest
failure with a freshly built `xtask` in an isolated target directory.

| Check | Observation | Owner action before acceptance |
| --- | --- | --- |
| `npm run verify:manifest` | [Host inventory](../../xtask/src/root_commands.rs) omits [the Marketplace build](../../modules.marketplace.toml). [Admin](../../apps/admin/Cargo.toml) includes `rustok-marketplace-listing-admin` and its [owner manifest](../../crates/modules/rustok-marketplace-listing/rustok-module.toml) declares it. | Reconcile the validation inventory with shipped profiles. Verify omitted and selected builds separately without making Marketplace a default. |
| [API surface](../../scripts/verify/verify-api-surface-contract.mjs) | The [shipping mapper](../../crates/modules/rustok-commerce/src/controllers/admin/shipping.rs) carries retryability in several branches. The check expects one occurrence. | Exercise each owner error through the HTTP mapper and reconcile the check with the observable retry policy. |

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
- [Blog metadata](../../crates/modules/rustok-blog/contracts/blog-fba-registry.json)
  records the consumed subset of `CommentsThreadPort`.
- [AI Product](../../crates/modules/rustok-ai-product/contracts/ai-product-fba-registry.json)
  and [AI Media](../../crates/modules/rustok-ai-media/contracts/ai-media-fba-registry.json)
  describe support adapters. Trace live calls through Distribution, including
  [generated image imports](../../crates/modules/rustok-distribution/src/ai_media.rs)
  via `LocalizedMediaImportPort`. The Media read descriptor alone cannot
  establish an executed read or a write.
- `ai-alloy` records `alloy_script_execution_policy` in `ai-alloy-policy-registry.json`.
- Page Builder/Pages, Media/SEO/Profiles, Search and foundation capabilities retain their
  own registries and plans; their status and verification scope must be read there.

Evidence whose filename contains `runtime-smoke` may be a source/metadata check only.
Read its execution status and commands before claiming a real owner invocation.

Uniformity rules:

1. **FBA remains the rollout name, not a mandatory type prefix.** Code-facing contracts use neutral names (`PortContext`, `PortError`, `*Port`, `provider`, `consumer`).
2. **Status source is local `docs/implementation-plan.md`, the central board is synced in the same change.** Do not leave `not_started` if there is active FBA provider/consumer evidence.
3. **Machine-readable metadata is mandatory for provider/consumer tracks.** [Page Builder](../../crates/modules/rustok-page-builder/contracts/page-builder-fba-registry.json) provides preview rendering and Pages consumes it. Reuse the existing owner registry format or explicitly extend it for a new responsibility.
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
General storefront queries use `execute_audience_eligible_search` and
suggestions use `SearchSuggestionService::storefront_suggestions` with the
resolved channel and audience. The opt-in [Product pilot](../../crates/modules/rustok-distribution/src/product_search/storefront.rs)
requires public Commerce admission and the configured catalog scope.
Verify refusal outside that scope before disclosing results, totals or
facets. Qualify each path separately from administrative queries.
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
5. optional Search ingestion split after replay, duplicate, lag, rebuild, and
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
5. Reproduce the bounded Media loopback cases on the candidate revision.
   Add isolated database and storage evidence for Media before qualifying
   the proposed isolated Search query service.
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
   captures the provider/consumer dependency profile, contract identity, degraded modes and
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

As of 2026-06-18 the fast gate `npm run verify:ecommerce:fba-registries` additionally checks in-process provider implementations at each operation level, if the registry declares `in_process_provider_impl`: read operations must call `require_deadline_semantics()?`, write operations with `idempotency_required = true` must call `require_write_semantics()?`, and read operations must not accidentally require write-idempotency. This closes anti-drift for typed context/deadline/idempotency semantics without running expensive compilation, but also does not promote status without runtime contract execution. For `order.checkout_completion` the same fast gate now additionally blocks premature `OrderService` in-process implementation (both registry metadata and source-level impl) until the registry contains `runtime_evidence.checkout_completion_owner_path.status = "runtime_verified"`; this protects the checkout completion boundary from a fake embedded provider without cart/result projection evidence.

As of 2026-06-29 `order` is promoted to `boundary_ready`: `crates/modules/rustok-order/contracts/order-fba-registry.json` contains `runtime_evidence.checkout_completion_owner_path.status = "runtime_verified"`, and `npm run verify:ecommerce:fba` checks the owner `OrderService` implementation for write/read policy, lifecycle delegation, locale-aware snapshot reload and typed unavailable result projection. Remote/base fallback smoke remains a condition before `transport_verified`.

As of 2026-06-18 `product` added to the ecommerce provider track as a catalog read provider: `ProductCatalogReadPort`/`product.catalog_read`, registry `crates/modules/rustok-product/contracts/product-fba-registry.json` and static evidence `crates/modules/rustok-product/contracts/evidence/product-contract-test-static-matrix.json` are included in `npm run verify:ecommerce:fba` together with product dependency in the commerce consumer registry.


As of 2026-06-18 `customer` added to the ecommerce provider track as a customer read-projection provider: `CustomerReadPort`/`customer.read_projection`, registry `crates/modules/rustok-customer/contracts/customer-fba-registry.json` and static evidence `crates/modules/rustok-customer/contracts/evidence/customer-contract-test-static-matrix.json` are included in `npm run verify:ecommerce:fba` together with customer dependency in the commerce consumer registry.


`cart` is an ecommerce provider through `CartCheckoutPort`/`cart.checkout`, covering checkout snapshots and lifecycle writes. Its registry and static evidence are included in `npm run verify:ecommerce:fba` together with the cart dependency in the commerce consumer registry.

As of 2026-06-18 `tax` added as a support provider track for cart tax calculation: `TaxCalculationPort`/`tax.calculation`, registry `crates/modules/rustok-tax/contracts/tax-fba-registry.json` and static evidence `crates/modules/rustok-tax/contracts/evidence/tax-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:tax:fba` without promotion to `boundary_ready` until runtime execution/fallback smoke.

As of 2026-06-30 the batch commerce-domain wave added no-compile runtime-order evidence for `product`, `pricing`, `inventory`, `customer`, `cart` and `tax`: module-owned `contracts/evidence/*-runtime-contract-smoke.json` are checked by the shared `scripts/verify/verify-commerce-domain-fba-runtime-smoke.mjs` with fixture regressions. The gate fixes the order of shared policy/idempotency -> owner provider -> typed error mapping and parity fallback/degraded metadata, but intentionally does not promote modules above `in_progress` until live provider execution.

As of 2026-06-30 the owner-provider wave added a unified no-compile runtime-order gate for `comments`, `rbac`, `workflow`, `region`, `media` and `outbox`: `contracts/evidence/*-provider-runtime-order-smoke.json` and `scripts/verify/verify-owner-fba-runtime-order.mjs` capture shared policy, idempotency, tenant/request validation, owner invocation/evaluation and typed error mapping. `comments` uses canonical `PortCallPolicy::write()`, which already applies write semantics inside the shared primitive. As of 2026-07-01 `outbox` registry/manifest migrated to the single `rustok_api::ports` contract, and the outbox-specific adapter moved to the owner crate, eliminating the reverse runtime dependency from `rustok-api`. Statuses are not promoted without live execution.

As of 2026-06-30 the orchestrator/capability wave added a unified no-compile runtime-order gate for `ai` and `page_builder`: `contracts/evidence/*-orchestrator-runtime-order-smoke.json` and `scripts/verify/verify-orchestrator-fba-runtime-order.mjs` capture AI support-adapter registry parity, direct runtime registration APIs, router fallback diagnostics markers, native/GraphQL admin transport boundary, and page-builder capability flag -> `PortCallPolicy` -> owner service call and authorization -> service call order. Statuses remain `in_progress` until live runtime/tenant evidence.

The consumer wave uses a unified no-compile runtime-order gate for `blog` and `seo`. SEO composes `MediaAssetReadPort` through `SeoMediaAssetReadProvider`; Product supplies its media UUID, while URL-only target records keep their owner descriptor. The static gate does not substitute for tenant/degraded consumer runtime execution, so statuses remain `in_progress`.

As of 2026-06-18 `comments` added as a provider track for generic comment threads: `CommentsThreadPort`/`comments.thread`, registry `crates/modules/rustok-comments/contracts/comments-fba-registry.json` and static evidence `crates/modules/rustok-comments/contracts/evidence/comments-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:comments:fba` without promotion to `boundary_ready` until runtime execution/fallback smoke.

As of 2026-06-19 `search` added as a provider track for search query/suggestions boundary: `SearchQueryPort`/`SearchSuggestionPort`/`search.query`, registry `crates/modules/rustok-search/contracts/search-fba-registry.json` and static evidence `crates/modules/rustok-search/contracts/evidence/search-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:search:fba`; as of 2026-06-29 executable no-compile runtime fallback/contract/invocation evidence promoted FBA status to `boundary_ready`, and live runtime contract execution remains a condition for `transport_verified`.

As of 2026-06-19 `blog` added as a consumer track for `comments.thread`: registry `crates/modules/rustok-blog/contracts/blog-fba-registry.json`, static evidence `crates/modules/rustok-blog/contracts/evidence/blog-comments-consumer-static-matrix.json`, no-compile source-smoke `crates/modules/rustok-blog/contracts/evidence/blog-comments-runtime-fallback-smoke.json`, manifest `[fba.consumer]` and fast gate `npm run verify:blog:fba` capture `CommentsThreadPort` dependency, fallback profiles and degraded modes without promotion to `boundary_ready` until real runtime execution.

As of 2026-07-22 `media` has compiled embedded/loopback runtime conformance for every `MediaAssetReadPort` and `MediaAssetWritePort` operation in `crates/modules/rustok-media/tests/port_conformance.rs`. The fast `npm run verify:media:fba` gate locks this runtime evidence to the provider registry and static matrix; FBA remains `boundary_ready` until isolated deployment evidence supports `transport_verified`.

The `seo` consumer track for `media.asset_read` is recorded in `crates/modules/rustok-seo/contracts/seo-fba-registry.json`. Product forwards its media asset UUIDs, which SEO resolves through the composed `MediaAssetReadPort`. Other target providers still return URL-only descriptors. The static matrix and `npm run verify:seo:fba` check this wiring and the declared fallback profiles. Promotion to `boundary_ready` requires live provider and degraded consumer execution.

As of 2026-06-20 `ai-media` has a support-consumer track for `media.asset_read`: registry `crates/modules/rustok-ai-media/contracts/ai-media-fba-registry.json`, static evidence `crates/modules/rustok-ai-media/contracts/evidence/ai-media-consumer-static-matrix.json`, runtime fallback smoke `crates/modules/rustok-ai-media/contracts/evidence/ai-media-runtime-fallback-smoke.json` and gate `npm run verify:ai-media:fba` capture `MediaAssetReadPort` dependency, adapter source markers, fallback profile and degraded mode; as of 2026-06-29 support-adapter smoke confirmed by `cargo test -p rustok-ai-media --lib` and status promoted to `boundary_ready`. `ai-alloy` added as a source-level policy track: `crates/modules/rustok-ai-alloy/contracts/ai-alloy-policy-registry.json` and `alloy_script_execution_policy` capture ownership of script runtime payload policy, allowed operations and descriptor runtime operation while runtime composition stays in `rustok-ai`.

As of 2026-06-19 `workflow` added as a provider track for admin read-projection boundary: `WorkflowReadPort`/`workflow.read_projection`, registry `crates/modules/rustok-workflow/contracts/workflow-fba-registry.json` and static evidence `crates/modules/rustok-workflow/contracts/evidence/workflow-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:workflow:fba` without promotion to `boundary_ready` until runtime execution/fallback smoke.

As of 2026-06-19 `rbac` added as a provider track for admin permission-decision boundary: `RbacPermissionDecisionPort`/`rbac.permission_decision`, registry `crates/modules/rustok-rbac/contracts/rbac-fba-registry.json` and static evidence `crates/modules/rustok-rbac/contracts/evidence/rbac-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:rbac:fba` without promotion to `boundary_ready` until runtime fallback smoke.

As of 2026-06-20 `tenant` added as a provider track for tenant read-projection boundary: `TenantReadPort`/`tenant.read_projection`, registry `crates/modules/rustok-tenant/contracts/tenant-fba-registry.json` and evidence `crates/modules/rustok-tenant/contracts/evidence/tenant-contract-test-static-matrix.json` are checked by gate `npm run verify:tenant:fba`; as of 2026-06-29 runtime contract/fallback smoke executed via `cargo test -p rustok-tenant --lib --tests`, evidence marked `runtime_verified`, and status promoted to `boundary_ready`; the current no-compile package `scripts/verify/verify-foundation-fba-runtime-smoke.mjs` adds source-locked fallback smoke `crates/modules/rustok-tenant/contracts/evidence/tenant-runtime-fallback-smoke.json` without running compilation.

As of 2026-06-20 `region` added as a provider track for region/country read-projection boundary: `RegionReadPort`/`region.read_projection`, registry `crates/modules/rustok-region/contracts/region-fba-registry.json` and static evidence `crates/modules/rustok-region/contracts/evidence/region-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:region:fba` without promotion to `boundary_ready` until runtime contract/fallback smoke.

As of 2026-06-20 `channel` added as a provider track for channel/default/host-target read-projection boundary: `ChannelReadPort`/`channel.read_projection`, registry `crates/modules/rustok-channel/contracts/channel-fba-registry.json` and static evidence `crates/modules/rustok-channel/contracts/evidence/channel-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:channel:fba`; as of 2026-06-29 no-compile executable fallback smoke promoted FBA status to `boundary_ready`, and full Rust runtime contract/fallback evidence remains a condition for `transport_verified`.

On 2026-06-20 Index v1 introduced a read-model/rebuild provider track. The destructive Index Engine rewrite removed that track completely: ports, contract identifiers, registry, evidence, verifier integration, projections, and runtime wiring no longer exist. Replacement Index FBA readiness is `in_progress` until new query/rebuild contracts and live provider-consumer evidence are published.

As of 2026-06-20 `outbox` added as a provider track for relay worker control boundary: `OutboxRelayPort`/`outbox.relay_control`, registry `crates/modules/rustok-outbox/contracts/outbox-fba-registry.json` and static evidence `crates/modules/rustok-outbox/contracts/evidence/outbox-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:outbox:fba` without promotion to `boundary_ready` until runtime contract/fallback smoke.

As of 2026-06-20 `email` added as a provider track for transactional delivery boundary: `EmailDeliveryPort`/`email.delivery`, registry `crates/modules/rustok-email/contracts/email-fba-registry.json` and evidence `crates/modules/rustok-email/contracts/evidence/email-contract-test-static-matrix.json` are checked by gate `npm run verify:email:fba`; as of 2026-06-29 targeted delivery-port tests executed via `cargo test -p rustok-email --lib`, disabled-provider noop fallback marked `runtime_verified`, and status promoted to `boundary_ready`; the current no-compile package `scripts/verify/verify-foundation-fba-runtime-smoke.mjs` adds source-locked fallback smoke `crates/modules/rustok-email/contracts/evidence/email-runtime-fallback-smoke.json` for disabled noop/SMTP delivery profiles without running compilation.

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
  contracts/                # owner evidence and registries when stored outside the manifest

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
   authorization and conformance evidence. [Product](../../crates/modules/rustok-product/ports/Cargo.toml)
   and [Media](../../crates/modules/rustok-media/ports/Cargo.toml) already
   package gRPC adapters in `ports/`. Verify enabled features separately.
4. **Transport adapters already exist, but not all are remote.** GraphQL/REST/`#[server]` live as
   thin adapters on top of owner service/port; gRPC will be another adapter profile, not a new
   business logic implementation.
5. **Machine-readable provider/consumer metadata is already part of the structure.** For
   Pages consuming Page Builder see the [provider registry](../../crates/modules/rustok-page-builder/contracts/page-builder-fba-registry.json)
   and its owner manifest. Keep this metadata tied to the actual binding.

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
4. Verify the contract build and embedded execution. Verify client and
   standalone profiles separately where claimed. Update the owner plan
   and readiness board together. Apply the [re-entry gate](#completion-and-re-entry-gate)
   to new remote work.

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
   same change. Label static `boundary_ready` evidence explicitly. Require
   execution for `transport_verified` and for any runtime claim.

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

To start a new remote pilot, identify the production need that embedded
execution cannot meet and schedule the work explicitly. Obtain an accepted
decision naming the owner, operations, storage impact, operating cost,
failure model, rollout and rollback. Execute the embedded baseline and
document the contract, transaction boundaries, delivery obligations and
comparison cases. During the pilot collect the remote evidence required
by [section 10](#10-unified-definition-of-ready-for-module-remote-migration)
before admitting production traffic.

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

Owners keep their domain errors. At the port boundary map them to
[`PortError`](../../crates/libs/rustok-api/src/ports.rs) with a stable
code, kind, safe message and retryability. Verify each supported adapter
preserves the intended public semantics and redacts private details.
A retryable error alone cannot authorize a repeated mutation.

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

Execute each selected operation through its real embedded consumer. Cover
success, invalid input, denial, cross-tenant access, unavailable providers
and applicable retry and recovery cases. Inspect persisted data and events
after a refused or interrupted write. For an optional binding, test both owners
present, each optional owner absent and revocation during work. Preserve
[unrelated operations](../architecture/overview.md#optional-capabilities-by-operation).

For each supported remote profile repeat the same cases through the
selected adapter. Compare business results and owner policy. Add network
loss after commit, deadline, cancellation and recovery. Record unsupported
operations explicitly. Reproduce historical evidence before relying on it
for a changed implementation.

## 5.4 Stage C Exit Criteria

- Each required effect has atomic capture and verified delivery under the claimed profile.
- Applicable contract cases passed through the consumer in the claimed profile.
- Replay, duplicate, reordered delivery and restart cases passed for each
  applicable effect. Record the reason when an operation has no such effect.

---

## 6) Stage D — Pilot 1 (async/read-boundary)

## 6.1 Candidates

- Search projection delivery through Events or a separately scoped Search query;
- AI enrichment/recommendations.

## 6.2 Steps

1. Establish the embedded consumer path and the result or durable effect it needs.
2. For asynchronous work verify the existing Events subscription, checkpoint
   and replay contract. For a synchronous result reuse the published read port.
3. Compose the selected implementation at startup and exercise the real consumer.
4. Compare latency, error rate, throughput, lag and retries against the agreed baseline.

## 6.3 Exit Criteria

- Functional parity with embedded profile confirmed.
- Metrics and tracing stable for at least the agreed observation window.

---

## 7) Stage E — Pilot 2 (Inventory Reservation)

## 7.1 Steps

1. Use [`InventoryReservationIdentityPort`](../../crates/modules/rustok-inventory/ports/src/lib.rs).
   Reserve under the effective tenant and channel. Repeat the same
   `reservation_id` and `external_id` after a lost response. Verify one
   allocation, refusal of mismatched inputs and no relocation after a
   visibility change. Never automatically replay the anonymous quantity
   mutations on `InventoryReservationPort`.
2. Exercise exact release, retirement of an unallocated identity and
   adoption by immutable Order lines. Race retirement against allocation.
   A closed identity cannot allocate later. Adoption cannot move stock.
3. Follow the [checkout journal](../../DECISIONS/2026-10-07-checkout-operation-invariants-owned-by-rust.md)
   through compensation and reconciliation. Test [checkout release](../../crates/modules/rustok-commerce/src/services/checkout_inventory_reservation_executor.rs)
   before adoption and Order cancellation after adoption. Refuse an ordinary
   checkout release of an adopted reservation.
4. Verify the [reservation change](../../crates/modules/rustok-inventory/src/reservation_events.rs)
   and [stock update](../../crates/modules/rustok-inventory/src/stock_events.rs)
   facts for the mutations that publish each. Check rollback and replay.
5. Compare peak checkout behavior through the selected provider. A remote
   adapter needs separate approval and conformance for these operations.

## 7.2 Exit Criteria

- Reservation commands are retry-safe.
- Compensations correctly handle controlled failures.
- Load profile does not degrade below agreed thresholds.

---

## 8) Stage F — Pilot 3 (Payment/Fulfillment/Product read/Pricing)

Select only the operations needed by the approved pilot. An external
payment gateway can be called from an embedded Payment module.

1. Trace `PaymentCollectionPort` and `ShippingOptionReadPort` through the
   selected checkout consumer. Verify payment recovery and shipping eligibility.
2. Compare `ProductCatalogReadPort` operations such as
   `read_product_projection` and `list_published_products` at equal scope.
3. Exercise `StorefrontCardPriceReadPort` only for its supported card reads.
   Preserve the same currency, membership and snapshot when price affects selection.
4. Check `TaxCalculationPort` rounding and overflow in the chosen profile.
   Use the [module table](#stock-optional) for current contract locations.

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

After the [pilot entry checks](#completion-and-re-entry-gate), admit a named
remote profile to production only with the following applicable evidence.
Whole-module deployment additionally requires a complete operation,
event/job, lifecycle/migration and public-surface inventory with resolved outgoing
dependencies and transaction boundaries:

1. Stable contract and passing consumer cases in both profiles.
2. Authenticated peer, trusted `PortContext` and equivalent enforcement of required dimensions.
3. Required Events contracts, atomic capture, delivery, replay and idempotency, or a documented absence of asynchronous effects.
4. No private foreign-table access. Disclose approved shared snapshots and prove equivalent consistency or refuse unsupported topologies.
5. Writes enforce deadlines and durable command identity. Test recovery
   after a lost response and refusal of conflicting reuse.
6. Health, readiness, metrics, tracing, failure and recovery evidence for the deployed configuration.
7. Verify the accepted decision against the observed provider, rollout, rollback and ownership impact.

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
