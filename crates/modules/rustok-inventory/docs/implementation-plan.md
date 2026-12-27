# Implementation plan for `rustok-inventory`


## Selected checkout cancellation/compensation native contract

The owner now binds its existing cancellation, compensation, adoption
verification and residual proof functions behind one
`InventoryCheckoutCancellationTransactionPort` with host-supplied
transaction type. Inventory retains all physical storage and Events;
Commerce correlates its immutable journal and Order lock, passing the
original borrowed native transaction. No SQL, migrations or receipt keys
change. Tracked fresh admission and SKU-less residual proof are distinct;
a withdrawn capability fails closed. Ordinary/incomplete historical path
remains under its existing Order/schema fence, and completed cancellation
replay remains Order-owned. The Commerce normal/build dependency graph
excludes Inventory's root; the native owner is dev-only in Commerce.
See the [Commerce plan](../../rustok-commerce/docs/implementation-plan.md#selected-native-checkout-cancellationcompensation-and-inventory-root-removal)
for scoped runtime results.

## Selected native shipment transaction contract

The host selects the public `InventoryShipmentNativePort<DatabaseTransaction>`
from the Inventory native factory. Its defining storage-neutral trait
extends the preparation contract, so Commerce cannot mix an independent
preparation reader with a different movement owner. The original proof
batch, elapsed deadline, checked allocations, provenance and Events
remain on the owner's exact native transaction implementation.
Preparation opens and rolls back its own proof-only transaction; movement
borrows Fulfillment's transaction and never commits it. Explicit
withdrawal or a standalone preparation binding cannot synthesize movement.
The owner runtime remains available for native test fixtures; production
Commerce receives only the selected contract. The remaining cancellation
participants still retain the Inventory root dependency. Runtime evidence
belongs in the [Commerce plan](../../rustok-commerce/docs/implementation-plan.md#selected-native-shipment-transaction-owner).

## Selected return-restock owner cutover

On base `6327825630`, the existing `InventoryReturnRestockPort` is selected
by the host. Native construction stays with Inventory's embedded adapter;
it reports the fresh tracked-restock capability from the selected Product
transaction reference. Commerce receives neither that reference nor the
Inventory factory for return completion. Fresh tracked returns require
the reported capability before refund/exchange/completion; SKU-less
selected goods require an owner-confirmed untracked result. No-goods
decisions need no stock port. Explicitly withdrawn or excluded bindings are
not reconstructed, and recovery calls the same selected port with saved
identities even when fresh tracked admission is unavailable. Existing native
allocation locks, return-item receipt, Events and stock commit are unchanged.
Native shipment and completed-checkout cancellation/compensation still
require Inventory's owner-root crate; counts remain unchanged. The actual
host selection regression is authored; runtime verification is recorded in
the [Commerce plan](../../rustok-commerce/docs/implementation-plan.md#selected-return-restock-owner).

## Commerce checkout pair and public visibility cutover

On base `6327825630`, the existing checkout availability/reservation pair is
defined by `rustok-inventory-ports::InventoryCheckoutPorts`, not the owner
runtime. The native factory still binds both capabilities over exactly one
Inventory store, event writer and selected Product reference. Commerce HTTP,
mounted/raw GraphQL, staged checkout and the compensation entry readers
consume the selected pair; a withheld or excluded owner cannot reconstruct
a local pair. A read-only availability binding is independent and cannot
fabricate identity reservation authority. The host derives the default
availability slot from the selected pair, respecting explicit separate read
selection. Pure public-channel metadata/allowlist visibility moves unchanged
to ports; the full stock query and quantity write remain with Inventory.
The existing compensation error-safe shim already wraps the public identity
port and retains its typed receipt/error adaptation. At that checkpoint native shipment/cancellation/return participants still
used Inventory owner runtime; the later selected-restock cut is recorded above.
Native shipment and cancellation retain the owner-root dependency; the existing owner-root declaration remains
until those selected transaction contracts are migrated. No declaration count
changed. Scoped verification: Inventory, Commerce and portable library tests plus
checkout, mounted owner failure, GraphQL parity and Inventory integration
targets produced 797 distinct passing cases after narrow fixture reruns; one
known pre-existing Order ship/deliver state-conflict case remains and three
were ignored. Isolated portable visibility: 7/7. Inventory strict layout,
availability/quantity context, Product catalog boundary, changed-file
remediation and architecture/table guards passed. The selected real server
host test is authored; its cold server build was stopped before the test ran.
No live PostgreSQL/deployed acceptance is claimed. CodeGraph traced the
previous carrier and actual consumers; the new symbol was not indexed during
the memory-intensive build, so exact source/caller and dependency inspection
verified the changed scope.

## Product runtime dependency cutover — 2026-12-23

Inventory's production crate depends on `rustok-product-ports` only. The real
embedded Product runtime is retained in dev-dependencies to test the actual
owner implementation; it does not participate in normal/build resolution.
Composition roots explicitly provide read and native transaction capabilities.
Product exposes an optional native reference pair with host-supplied handle
and error types in the portable contract crate; only Product's own runtime
constructs the embedded adapters. Inventory's service, checkout, physical
shipment, return restock, cancellation, source history, stock projections and
reverse lifecycle entries accept selected capabilities rather than creating
Product. Mounted cart HTTP/GraphQL/SSR uses the selected checkout or Product
authority. Native compatibility paths at Commerce/Distribution/server roots
are explicit, not an Inventory fallback.

The unused Inventory-specific generic database fallback API was removed;
ordinary channel availability uses the selected Product policy read port and
Inventory-only quantity read. Native pool or borrowed-transaction projections
use the same verified Product structural-proof contract before reading stock.
A pool scope rolls back; a borrowed transaction is never replaced or committed
by the projection. Transactional shipment/restock/cancellation and retained
source events propagate the original selected native capability through all
owner proofs and locks. Missing authority is not permission to query a local
Product schema. The native transaction contract intentionally does not promise
remote cross-database atomicity.

Normal/build Cargo tree and a separate Inventory library check contain no
Product runtime; Inventory ports remain ORM-free. The explicit co-located
fixtures and host test definitions still exercise real Product ownership.
144 Inventory and 26 Product ports library tests passed, along with 46
source-contract cases and the manifest/table parity check. The official
`xtask module lint inventory --fba` passed. The Commerce server profile,
Inventory Admin SSR and Cart Storefront SSR compile with the explicit
bindings; Commerce and Distribution unit and integration test targets and
the two selected migration smoke test targets also type-check. The
embedded browser/PostgreSQL host test and full workspace/deployment suite
remain separate maintainer/CI checks. Strict layout is independently
verified, not a deployment claim. Scoped Inventory and Product ports
Clippy (`--lib --tests -- -D warnings`) passed.

## Selected native deletion, history and reverse stock reads — 2026-12-23

The Product native reference declaration now also exposes a nonlocking
structural parent proof, ordered tenant cursor with lookahead, complete
nonlocking owned SKU subset and sorted deletion lock. Product's original
tenant/parent SQL and lock order remain in Product. Inventory source snapshots,
baseline pages and warehouse visibility use the native reference supplied to
`InventorySourceHistory`; missing or malformed capability/response cannot
advance a baseline. Source events for selected quantity/reservation and reverse
bootstrap/deletion reuse the same native reference and caller transaction
rather than reopening a local Product authority. The server's Product read and
command lifecycle adapter select the same reference instance.

The reverse lifecycle adapter now uses that selected native reference for its
transaction-bound stock projections, including the exact sorted positive owned
SKU subset before stock-only reads. A pool-handle projection selects a short
read scope and rolls it back, while the caller's borrowed transaction is never
replaced or finished. Legacy shipment/return/cancellation batch checks and
source-channel reads now traverse the native interface using their explicitly
embedded compatibility binding. They still need host-selected factory
migration, as do ordinary nontransactional read helpers. No direct Product
data SQL remains in the deletion or source-history source files; the native
pinned-schema preflight still checks the required co-located table names.

Verified: 144 Inventory library and 26 Product ports library tests passed.
Actual selected owner tests cover a foreign parent, cursor after the only
owned SKU, complete sorted deletion lock, wrong/missing provider scope, and
absence of fallback for reverse stock projections. The source-history fixture
rejects a missing selected capability before progressing the original baseline
page; resubmitting that same page with the real owner succeeds. Existing
quantity, source history, physical rollback and reservation tests remain green.
46 source/negative contract tests and five table-check tests passed. Base and
gRPC-client Product ports dependency graphs are ORM- and runtime-free. The
selected Commerce server and Inventory Admin SSR libraries compiled. Strict
Clippy for Inventory and Product ports libraries/tests passed after the
diagnostic-only `inspect_err` correction. Source guards for catalog deletion, history, quantity, stock events, adoption and
return restock passed; broader preexisting Search/Iggy/source-delivery drift
remains outside this migration. The separate Commerce integration binary was
not executed in this pass.

CodeGraph before the change found 14 affected native-contract symbols,
45 history-related symbols and the four deletion proof symbols; after edits the updated
index traced selected parent, reverse projection and deletion proof consumers.

Remaining: direct owner imports survive only in the compatibility factory and
ordinary reference/public-channel read modules (outside test-only imports).
The normal manifest Product runtime edge is therefore still present. Do not
claim strict Inventory FBA, independent deployment or remote transactions.

## Selected native Product transaction capability and reverse lifecycle — 2026-12-23

The Product-owned stock lifecycle trait, inputs and stable blockers now reside
in `rustok-product-ports::inventory_lifecycle`. Its native connection,
transaction and database-error types are associated types chosen by the host;
Inventory implements it with no Product runtime import in the reverse adapter,
and Product maps the lossless error into its existing catalog errors. No new
transaction, independent commit or network transaction is introduced.

The separate native Product reference port uses the same caller transaction
for nonlocking tenant/parent reads and the existing Product-owned SKU lock.
Inventory checks selected references for tenant, SKU and nonnil parent identity.
The host binds both Product capabilities from the same selected runtime.
Quantity set/adjust, anonymous reservation/release and durable reservation
acquisition/release/retirement and adoption route through that capability. A
read-only Product selection cannot fall back to a local transaction; adoption
uses a bounded selected nonlocking batch proof. Product's embedded
bootstrap and SKU sync use an explicit native compatibility binding.
The previous parent/variant-before-child-lock order, zero/replay behavior,
transactional outbox and caller rollback remain unchanged.

Verified: 143 Inventory library and 26 Product ports library tests passed.
The actual Product native owner sees uncommitted policy in the caller
transaction, rejects a foreign parent and observes the original policy after
rollback. Selected-provider tests use a database without Product tables and
reject absent/foreign, duplicate/overbroad or incomplete reference scope.
The reverse lifecycle projection sees uncommitted stock, refuses a foreign
tenant, and does not independently commit. All finite Inventory blocker
mappings and the original storage error/variant-not-found survive Product's
error boundary. The base and gRPC-client Product ports normal/build graphs
contain neither ORM/SQLx nor Product or Inventory runtime. The manifest/table
and targeted availability, quantity, lifecycle and stock source guards passed;
five table-check unit tests passed. The Commerce server and Inventory Admin SSR
libraries compiled in the selected feature profile. The Commerce catalog
integration source was updated to exercise the lifecycle port, but that
separate integration binary was not built/run in this cold-target pass.
The broad Search-related reservation-events
guard and one stock-events negative fixture still have preexisting Search drift;
the two legacy diagnostic owner-call patterns and Commerce invocation trace
also remain baseline findings. No broad clean-guard claim is made.

CodeGraph reported over one million unresolved references and pending
modifications; GitNexus reported not indexed. Source call-site review was used
for the affected owner/consumer/deployment roots rather than claiming a clean
graph impact result.

Still open: remaining batch identity helpers, Product deletion proof,
source-history and legacy native compatibility composition import Product
runtime. Do not mark Inventory strict FBA until the runtime edge is removed
and the actual selected graph is checked. No external module or cluster claim.

## Selected Product availability policy — 2026-12-23

The read slice consumes `ProductVariantInventoryReferenceReadPort` from
`rustok-product-ports`. Product owns the nonlocking tenant/variant/parent
projection and backorder policy; Inventory's availability and channel stock
checks validate the selected response and read only Inventory storage. The
host retains the capability from the same selected `ProductCatalogReadRuntime`;
missing owner/capability, foreign identity, malformed policy and stalled reads
fail closed. The caller's read deadline is capped at two seconds; the delegated
service grant retains correlation/context without forwarding unrelated claims.
The native Admin service and mounted checkout obtain the selected capability
from host composition. Explicit embedded compatibility constructors still
select the real local Product provider, never manufacture policy from local
Inventory state. The storefront stock reader now imports the portable Product
identity trait rather than its root re-export.

139 Inventory library tests passed, including the real Product read verifying
service admission, parent-tenant mismatch and refreshed policy, plus selected
Inventory reads without Product tables, channel-limited stock, missing and
foreign provider and bounded timeout. The Commerce server and Inventory Admin
SSR library checks compiled; strict Clippy passed for Inventory and Product
ports libraries and tests. The Product ports normal/build dependency graph
contains neither an owner runtime nor SeaORM/SQLx. The availability source
guard and manifest/table parity guard passed. The broader Inventory diagnostic
guard has the same unrelated findings as HEAD before this change; the existing
Commerce registry guard still reports a Payment source-path mismatch. No new
server integration binary was linked in this run (available disk space was
under 2 GiB). This slice does not change co-located
reservation, quantity, SKU history, deletion or reverse Product bootstrap locks.
Inventory's normal graph now declares Product ports AND Product runtime. Strict
layout remains blocked on Product's runtime, so the native transaction adapter
and reverse stock collaboration are the next separate boundary. Keep Product
variant lock and parent-proof operations in the caller's transaction; do not
replace them with the nonlocking public read or move Product SQL into Inventory.
Review quantity/bootstrap, deletion and source-history participants together,
then move the reverse Product stock adapter to explicit composition while
preserving blocker/error mappings and acyclic owner runtime dependencies.
No wire/gRPC transport or remote reservation is claimed.


## Selected Index consumer continuation (2026-11-02; source only)

- [x] Author selected Distribution schema/source/real sealed listeners using only native Inventory
      history and freshly authenticated current service contexts. This is not compiler/runtime evidence.
- [x] Author exact committed Changed identity verification, authoritative minimum-version load,
      immutable owner mutation UUID and generic durable upsert/tombstone before handler success.
- [x] Author activation's original-baseline-UUID durable pending enqueue before success, including
      empty baselines; exact-job fencing, bounded generic ModuleWork replay and checkpoint resumption.
- [ ] Integrate bounded automatic page-failure backoff and authorized original failed/cancelled-job
      recovery. The existing runner terminalizes page errors; do not count normal yield leases as
      consecutive failures or invoke the retry store after lease terminalization.
- [ ] Verify compiler, real service credentials/current grants/module availability, secret rotation,
      PostgreSQL SQL/locking/concurrency, original-ID restart/yield/cancel/ACK and broker/digest admission.
- [ ] Complete native/HTTP/GraphQL/Next/Leptos operator recovery and deployment preflight for older
      active baselines/missing historical facts. No reset, forged history or replacement UUID.
- [ ] Admit Inventory/Index convergence and Product step-8 evidence. Registry/source presence or
      enqueue success is not a complete source, absence certificate or globally ordered watermark.

The targeted source review reuses the canonical authenticated principal mapper without changing
service identity, bypasses the shared secret cache through its canonical owner, refuses orphan replay checkpoints/unproven
completed status, fixes PostgreSQL inbox schema-version decoding and repairs regression SQL.
Seven additional Rust and five Node regression definitions are authored, not executed; no retry,
operator-recovery, deployment or readiness gate is advanced.

[Actual boundary/configuration](../../rustok-distribution/docs/inventory-index.md),
[generic refresh contract](../../rustok-index/docs/m5-source-refresh-event.md),
[source packet](../contracts/evidence/source-index-consumer-source.json).
The prior publication/history packets remain historical source-only evidence. No tests, build,
SQL, migrations, credentials or application runtime were executed for this continuation.

## Source canonical delivery continuation (2026-11-02; uncompiled)

This bounded slice adds sealed changed/activation facts through the existing canonical outbox,
retains original envelope identities and forwards current caller actors across every real
owner writer, including Product bootstrap and both guarded deletion callers. It uses the
[owning contract](../CRATE_API.md#inventory-source-canonical-delivery-2026-11-02-source-continuation).
No historical migration or delivery history is rewritten. Journal reads never republish events.

- Real tracked changes use their retained change UUID and exact committed source version.
- Staged baseline rows emit no per-SKU source facts. Final activation, page receipt, checkpoint
  and one activation fact share the same owner transaction, including the empty baseline.
- Memory and Iggy fan-out require actual acknowledged module handling for Inventory facts;
  missing handlers cannot turn into broker-only success. Remote cursor ACK stays separate.
- Add focused unrun regression definitions for schema/identity/actor/no-op/rollback/replay/
  activation/relay refusal. Tests remain maintainer-run.
- At this publication handoff the selected Distribution consumer was absent; the newer source
  continuation above authors it. Full native/HTTP/GraphQL/Next/Leptos recovery remains pending.
- Current-installation history is unknown; no source status observation re-creates omitted
  historical source facts or activation. Live cutover still requires explicit preflight/recovery.
- Cargo/rustc are unavailable; typing, schema digest admission, SQL/backend/concurrency/Iggy/
  restart/runtime and Index/step-8 readiness remain unverified.

Source-only verification is recorded in the [canonical-delivery packet](../contracts/evidence/source-delivery-source.json):
20/26 direct guards pass; six dirty-entry-equivalent refusals remain (five byte-identical,
one exception equal after absolute snapshot-root normalization only). Twenty Rust syntax/format,
four MJS syntax, three JSON, 26 Prettier, whitespace and new-link checks pass. All 669 entry
migration Rust files, manifests/lock and pinned historical wires/digest remain unchanged. This
is not Rust typing/backend/runtime evidence and none of the 26 Rust/10 Node definitions ran.

## Inventory source history continuation (2026-11-01; uncompiled)

The next bounded owner slice implements explicit paged current-state baseline, positive
Inventory-only source revisions, retained deletes, a same-transaction source-change journal
and bounded owner reads. It is not the selected generic Index integration or an audit.
See the [owner contract](../CRATE_API.md#inventory-source-history-2026-11-01-source-continuation).

- Migration I027 creates empty owner tables only; historic migration payloads/data are untouched.
- Explicit permission-checked start/page/status commands retain baseline and page identities.
- A building baseline fences actual domain writes; durable original-page replay is read-only, stale new page
  requests refuse. Page size 1–128 and total complete level count 4096 bound work atomically.
- Quantity, ordinary/identity/anonymous reservation, shipment/cancel/restore/reopen/return,
  fresh Product bootstrap and exact guarded deletion participate through existing owner plans.
- Replay, zero, stock no-op, physical preparation and reservation adoption do not advance.
- Stored snapshots/versions and immutable changes share domain rollback; retained tombstones
  outlive live Product/item identities. Missing load is unverified, never absence.
- At the owner-history handoff canonical publication/relay was still pending; the current
  continuation above adds that source slice; the latest selected-consumer section supersedes the
  missing Distribution source/bridge/worker code boundary. Actionable cross-client recovery remains pending. The journal is not a globally
  ordered outbox and the Index source must not be marked ready.
- 18 Rust/8 Node focused definitions are added, all uncompiled/unrun. Native baseline commands
  enforce the actual context budget through the core timeout helper, await rollback on work
  failure, and treat commit timeout as unknown. Creator-actor reassignment is not implemented.
- Apply I027 before matching binaries; uninitialized installations still need the empty tracking
  tables. No compiler/tests/SQL/migrations/runtime checks have been executed in this environment.

## Quantity writer prerequisite (2026-11-01; source only)

Source now consolidates Product's real bootstrap update and all native set/adjust facades into
one Inventory-owned quantity plan. The [owner API](../CRATE_API.md#canonical-quantity-writes-2026-11-01-source-continuation),
[decision](../../../../DECISIONS/2026-03-25-commerce-module-split-product-pricing-inventory.md#quantity-writer-consolidation-2026-11-01)
and [source packet](../contracts/evidence/quantity-writes-source.json) record the contract.

- Concrete caller transaction, current nonnil tenant/actor/Variant, positive saved item/levels;
  missing state refuses rather than recreating stock identity or succeeding silently.
- Complete 4096-level bound plus overflow sentinel, original tenant-location locks before the
  current binding reread, checked wide arithmetic, exact-one conditional target stocked update.
- Existing code=`default`/oldest-active selector with deterministic UUID ties; no warehouse,
  first-level, allocation, archived-location or missing-level fallback is invented.
- Global available target preserves reserved/incoming, all metadata and other locations. No-op
  stock plans are read-only and need no outbox table; signed no-op availability remains valid.
- Existing v1 stock-event compatibility is checked before effects; negative old/new global
  snapshots refuse explicitly. Canonical root publication and adjust-only low notification share
  native/Product rollback, without changing the quantity-free reservation fact.
- Product response and visible-channel projection sums are wide/checked, not order-dependent
  saturation. Visibility is not authoritative absence and these readers are not a new Index source.
- Typed owner/native/Product/HTTP/GraphQL policies preserve storage/unknown classes. Durable
  Product receipt replay does not execute a new stock plan; retry hints are not final outcomes.
- **33 Rust/10 Node new focused definitions, all unrun**; existing guard/API regressions were
  migrated without execution. Direct read-only guard: `node scripts/verify/verify-inventory-quantity-writes.mjs`.
  Cargo/rustc, real isolation/locking/phantom/rollback/concurrency and client/runtime proof remain gates.
- MySQL isolation admission uses active explicit-transaction Performance Schema metadata for the
  same connection, never its session default. Missing instrumentation/inactive metadata refuses;
  query/decode failure propagates without fallback. Actual metadata permissions and nondefault
  transaction/session mismatch scenarios remain real-MySQL maintainer gates.
- Traced Product `update_variant` → quantity hook → Product publication →
  `get_variant_in(&txn, ...)` → `BootstrapService::load_available_quantities(conn, ...)` →
  checked owner aggregation → result recording → commit. The response uses the same transaction,
  not a legacy Variant scalar, a separate connection or a quantity-result override.

### Executed source checks and blockers

23 direct read-only guards: 19 passed, four failures exactly match the immutable dirty-entry
source (same output bytes and exits). The four are `verify-inventory-availability-quantity-context.mjs`
(exit 2), `verify-inventory-port-diagnostic-safety.mjs` (exit 2),
`verify-ecommerce-public-port-error-safety-v2.mjs` (exit 9) and
`verify-product-catalog-receipts.mjs` (exit 1). No unrelated remediation or readiness promotion.
The baseline reconstructed every one of 13140 task-entry files; source-only packet records hashes.

32 scoped Rust files parsed with zero syntax errors and passed Scalar formatting; four MJS files
passed Node syntax without importing companions; four JSON files parsed; all eight MJS/JSON paths
passed Prettier. Eleven changed Markdown files have 19 new resolved links/five distinct new
per-document script references and no new trailing whitespace. All 668 task-entry migration-directory files and the root-event
digest are unchanged. Client source is unchanged relative to this task's dirty entry, not clean main.

The canonical remediation gate passed diff invariants, including a separate exact task-entry
comparison with six new files; architecture metadata failed because Cargo is absent, before clippy.
No compiler, tests, SQL, migration, locking, relay, browser or runtime proof is claimed.

Inventory admin's existing generic error redactor is unchanged; this is not full actionable
Next/Leptos recovery parity, an idempotent native stock command or an operational readiness claim.
No migration or event digest is rewritten. No baseline/backfill, Inventory revision/tombstone,
all-writer publication or generic Index registration is added; those remain the next owner slice.

## Catalog deletion safety (2026-11-01; source only)

The Inventory → generic Index investigation exposed a prerequisite: the native Product
lifecycle hook deleted all reservation history and stock levels before removing an item.
That behavior is not an admissible owner tombstone. This slice hardens the existing native
hook and both Product callers; it does **not** implement an Inventory Index source/version.

The contract is a concrete caller transaction, current nonnil tenant, at most 256 distinct
SKU identities and a complete 4096-level plan (4096+1 overflow probe). Tenant-proved Variants
and items lock in Variant UUID order shared by native stock writers. Missing Inventory
identity is not zero-stock or absence proof. Any reservation row, shipment proof or returned-
stock ledger reference preserves the SKU, including zero/released/deleted/terminal history
and contradictory saved labels. Existence probes project only keys. All stocked, reserved
and incoming counters must individually be zero; net availability is not deletion proof.

Original tenant-owned locations lock before levels; archived empty locations need no
reactivation. The complete current level key/binding set is revalidated before any delete.
PostgreSQL requires READ COMMITTED; other isolation refuses. MySQL uses current locking
reads, and SQLite relies on its transaction/snapshot writer exclusion. Exact-one conditional
level/item effects share Product's transaction and rollback. There is no reservation/history
purge, stock disposal, replacement SKU, new event family or observation-generated revision.
Additive reference indexes support the real bounded existence probes; applied migration
history and all receipt keys/columns remain unchanged. Product bounds the whole child list
before cleanup, preserves publication/default-SKU rules and exposes typed actionable refusals.

Implementation, both real callers, finite Product policies and focused regression sources are
synchronized. The [source packet](../contracts/evidence/catalog-deletion-source.json) and
read-only `scripts/verify/verify-inventory-catalog-deletion.mjs` retain the separate source checks.
There are 31 additional Rust definitions (9 Inventory pure, 15 Commerce persistence, 3 Product
policy, 2 HTTP and 2 GraphQL) and 10 Node companion definitions; **none were executed**.
Snapshots cover complete local owners/prices/events, retained nullable shipment proofs, ignored
conditional effects and immutable refusal-receipt replay. Pure source inspection is not SQL proof.

No compiler, SQL, backend locks, migration or runtime behavior is certified in this environment.
The maintainer runs the tests. I026 adds only the three real history-reference lookup indexes,
after I016/I024/I025; its down removes only indexes. Normal index creation may block writers:
use a controlled rollout window, preserve backups and inspect backend plans/locks before enabling
matching binaries. Existing historical migration payloads, receipt keys and rows are untouched.
Foreign-key cascades, unrestricted SQL and historical downgrades are not certified by this
multi-row service guard; it is not a database-wide prevention or reconciliation mechanism.

Product owns complete graph/publication/default-SKU policy and the enclosing rollback. Known
stock/history/changed conflicts follow its finalized nonretryable failure receipts; invariant and
storage uncertainty remain unknown, never inferred from retry advice. Native/HTTP/GraphQL copy
uses the same finite policy. Existing Next recovery still needs real execution. Leptos Product
CRUD still selects the generic GraphQL lifecycle gateway/redaction, with non-durable retained
CRUD keys and no general native CRUD cutover. Actionable full-client retention/recovery parity
and a general retirement/disposal workflow remain incomplete; no destructive SKU UI is enabled.

### Executed deletion source checks

- The dedicated deletion guard passes, including 31 Rust/10 Node definition checks and 11
  historical Inventory migration hashes. The 15 Commerce definitions include empty corrupt
  root-graph refusal as well as whole-batch stock refusal; no callbacks/owner code were run.
- Of 17 scoped read-only guards, 15 pass. `verify-ecommerce-public-port-error-safety-v2.mjs`
  retains nine findings and `verify-product-catalog-receipts.mjs` retains two `set_variant_axes`
  source-location findings. Their exact outputs equal the hash-proven task-entry dirty baseline,
  not a claim about clean main; neither gate is called green or weakened to hide the failures.
- Tree-sitter parses 35 task-changed Rust files without syntax errors; Scalar WASM rustfmt is
  idempotent over the same 35. Four Node syntax checks and six focused Prettier checks pass.
  These checks do not expand macros, establish types or compile default/SSR/hydrate features.
- All 667 baseline migration-directory Rust files were compared: 666 are unchanged; only the
  Inventory registration file adds I026 and its dependencies. All 607 non-`mod.rs` baseline
  payloads remain byte-identical. I026 exists in source only. The canonical event digest bytes
  remain unchanged and were not regenerated; prior pending digest admission stays pending.
- The 15 new/updated documentation sections have 31 valid local links/packet paths and 11
  existing source-script references. Scoped whitespace checks also pass, including new files.
  This is not a global documentation/ADR governance pass.
- The unsuppressed scoped remediation gate passes diff invariants but stops at architecture
  `cargo metadata`: Cargo is unavailable. Architecture/clippy/compilation are **not** certified.

All new regressions remain unrun, including SQLite trigger fixtures; no backend, migration,
receipt, relay, runtime, client recovery or Index readiness is promoted. Detailed commands,
preexisting failures and remaining gates are retained in the source packet.

Remaining Index work: decide and persist Inventory-owned positive revisions, baseline and
retained tombstones; cover every native set/adjust, reservation, shipment/restore/reconsume,
return and Product bootstrap writer; add canonical publication and selected source/bridge/
worker registration with real backend and convergence evidence. Bootstrap quantity updates
and native set/adjust arithmetic are identified writer gaps, not certified by this deletion
slice. Do not borrow Product revisions or broaden the UUID-only reservation fact silently.

## Reservation adoption into Order (2026-10-31; source work)

Ordinary bounded Product step-8 continuation, not an audit phase or readiness promotion.
[Owner API](../CRATE_API.md#reservation-adoption-into-order-2026-10-31-source-continuation),
[Commerce handoff](../../rustok-commerce/docs/implementation-plan.md#inventory-owned-reservation-adoption-2026-10-31)
and [ADR 10h](../../../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md#10h-inventory-owned-reservation-adoption-into-order-2026-10-31)
are the contract; the implementation is uncompiled and regression sources are unrun.

- The existing identity port now has `adopt_inventory_by_identity`, with mandatory write
  admission and the same safe owner wrapper. The batch is nonempty and bounded at 1024;
  all UUIDs, positive quantities, unique reservation/external/Cart-line/Order-line identities
  and disjoint source/target line IDs are checked before storage.
- Tenant-proved Variant UUIDs precede deterministic item locks. Reservation reads/locks are
  constrained to those items; the owner validates external identity, original location,
  quantity, active state and operational source provenance. Original tenant-owned locations
  remain usable for adoption/replay after visibility retirement or legacy archival; no
  current availability, publication, Pricing, backorder-policy refresh or location reselection occurs.
- All reservation and reserved-level coverage checks precede binding writes. Counter sums use
  checked arithmetic; missing/ambiguous/insufficient reserved levels refuse. On-hand stock is
  deliberately not an eligibility check for an existing backorder allocation. Levels, quantity,
  external IDs and location never change during adoption.
- New bindings update only the owner line/Order provenance and description/timestamp. Exact
  already-adopted rows do not refresh timestamps or rewrite metadata. Released or partially
  consumed reservations refuse rather than being restored. Original exact release identity
  continues to work after adoption.
  The current release writer and historical disposal/supersession migrations were traced before
  treating metadata as passive payload: non-null terminal markers also refuse an apparently
  positive active row, without erasing markers or resurrecting a prior allocation.
- Full saved metadata plus both target fields is measured against the existing physical
  32 KiB limit in one backend-native batch projection before the first write: PostgreSQL
  JSONB text bytes and SQLite JSON object bytes, not character counts or a guessed compact
  JSON length. `inventory.adoption_metadata_too_large` is nonretryable; no metadata is
  truncated/dropped. Unsupported storage refuses explicitly. Exact replay does not resize
  the unchanged payload. The SQL projection itself remains unexecuted here.
- Crate-root and `ports` factory/concrete paths all use the same admitted wrapper; private
  persistence cannot be constructed through a public bypass. Missing/zero deadlines refuse
  through the canonical policy before storage. Commerce also checks positive inherited
  deadline before timeout/provider polling; a zero timeout is not admission.
- Current allocator `inventory_identity_port` source and known prior adopted
  `checkout_operation` source are distinguished. Known compaction-marked rows may lack the
  Cart/operation labels that the applied compaction migration intentionally omitted;
  contradictory retained labels and missing immutable identities refuse. Commerce verifies
  its own journal identity. No historical marker, label, schema or migration is rewritten.
- Commerce passes its already-selected identity capability, correlates the complete owner
  reply, then commits its own mapping and checkpoint separately. Partial handoff recovery
  reuses existing identities; there is no cross-owner transaction or new receipt. False owner
  retry advice parks the unverified handoff, not automatic compensation/release/reallocation.
  A local replay read/provenance error is not proof that a previous owner call had no effect;
  the same bounded recovery policy covers it. Recovery preserves the original typed cause
  before its compensation lookup, including when journal parking already succeeded.
- Existing Inventory and Commerce FBA registries declare the live identity port and three
  operations. Six Inventory matrix cases remain `static_locked_runtime_pending`; smoke stays
  `executable_no_compile`. Original diagnostic evidence has a separate source continuation,
  not fabricated runtime proof. Earlier Cart declaration/matrix assertion drift is synchronized
  without dropping locked-observation/context assertions or promoting their status.

### Source verification and maintainer gates

Read-only guard: `node scripts/verify/verify-commerce-checkout-inventory-adoption.mjs`.
The [Commerce source record](../../rustok-commerce/docs/implementation-plan.md#inventory-adoption-source-evidence)
records executed static checks separately from unrun regression sources. The guard's companion
MJS cases, Inventory library cases, Commerce library cases and registered
`inventory_service_test` / `checkout_service_test` targets remain maintainer-run.

No Rust types/lifetimes/features, SQL/rollback/contention, crash/lost-response recovery,
mounted/remote provider parity or complete shipment/cancellation/return/outbox/Index chain
is certified. Cargo/rustc are absent. No reservation outbox publisher or stock hold is added;
existing quantity-only reservation weaknesses and wider step-8 convergence remain open.

## Product downstream stock continuation (2026-10-30; source work)

Ordinary Product step-8 work, not an audit-ledger advancement. Source is written, not
compiled or database/runtime-certified; the maintainer runs tests.

- New identity allocation probes up to 4096+1 candidate SKU levels and refuses overflow,
  never truncates. It filters active tenant-owned stock locations with the same Inventory
  channel-visibility helper as public availability, including when backorders are allowed.
- Explicit availability request channel and trusted context must normalize to the same
  nonblank slug. No selectors means global; zero-quantity availability probes remain valid.
- Existing matching receipts precede current eligibility. Replay keeps the original location
  after archival/visibility changes; release uses that location and stays idempotent. Only
  new reservations receive owner-controlled `allocated_channel_slug` provenance. This is not
  an authorization/eligibility receipt and there is no historical metadata backfill.
- Public crate-root and `ports` paths expose the same admitted wrappers. `ports.rs` is now
  compiled privately as `ports_impl`, avoiding a public raw-implementation bypass while
  retaining DTO/trait and factory paths. Touched entry logs use only bounded request facts.
- Unexecuted regression sources cover channel contradiction/normalization, public entry wiring,
  visible versus larger hidden stock, global refusal, archived receipt replay/exact repeated
  release and hidden-stock backorder refusal. Persistence cases are included from Commerce's
  registered `inventory_service_test` target, not assumed auto-discovered.

Selected Scalar syntax/format checks and the owner/local/port diagnostic source guards are
not tests, compilation, SQL/concurrency or mounted evidence. The architecture dependency guard
is blocked by the missing Cargo toolchain. Historical migrations, receipts and stock links
are untouched. Availability numbers (`available_quantity`/`in_stock` on reservation outcomes)
remain global/descriptive, not proof of a location's channel eligibility. Candidate bounds
apply to initial allocation, not replay or every inventory read. Location eligibility races,
shipment/return/cancellation effects, event/outbox/projection convergence and selected remote
execution remain open in the owning plans; this slice adds no reservation outbox publisher.

## Current state

`rustok-inventory` owns stock, reservations, availability, public-channel
inventory projections, and the inventory admin read/write surface. Commerce
uses owner public-channel availability for cart and checkout; it must not
recreate backorder, tenant/channel/locale, or stock lookup policy.

Inventory admin stock operations are owned by native/transport mutations:
set quantity, adjust quantity, reserve, release reservation, and check
availability. The admin package uses `HostRuntimeContext` and a typed
transactional event bus, is host-neutral, and intentionally has no GraphQL
fallback for this current operator surface.

Mounted Inventory admin native endpoints use static public error envelopes for
framework extraction, runtime dependency, read, and write failures. Original
owner causes remain in structured diagnostics with per-call correlation,
tenant, actor, subject, and request channel/locale context when available. The
source contract is guarded by
`scripts/verify/verify-inventory-admin-native-error-safety.mjs`; runtime evidence
has not been executed or promoted.

The Inventory admin client transport facade independently fails closed after the
native call. All eight read/write operations create a per-call correlation
context, retain the original `ServerFnError` only in structured diagnostics, and
return one static `InventoryTransportError` message. Tenant, product, variant,
locale, filter, and numeric request values are represented only by safe
presence/length shape facts. This source contract is guarded by
`scripts/verify/verify-inventory-admin-client-transport-error-safety.mjs` and
remains unvalidated.

The canonical durable reservation wrapper now retains correlation, closed
operation labels, bounded context shape, bounded reservation/request shape,
stable code, retryability, closed error-kind labels, and error-message
presence/length. It no longer records complete `PortError` values, raw context,
raw UUIDs, exact quantities, raw external IDs, or tenant UUID parse causes.
Admission, tenant-validation, and exact stable local-outcome mappings return the
same errors unchanged. This source contract is guarded by
`scripts/verify/verify-inventory-reservation-owner-context.mjs` and
`scripts/verify/verify-inventory-reservation-local-context.mjs`; execution
evidence remains open.

`BootstrapService` owns default-location creation, initial item/level creation,
variant-record cleanup, and batched available-quantity reads when product
creates or deletes variants. This is a native transaction-sharing bootstrap
exception: no GraphQL/REST bootstrap contract exists, while public availability
and reservation contracts remain inventory-owned.

## FFA/FBA boundary

- FFA status: `in_progress`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`
- Admin native error safety: `source_ready_unvalidated`
- Admin client transport error safety: `source_ready_unvalidated`
- Durable reservation owner diagnostic safety: `source_ready_unvalidated`
- FBA provider contract: `InventoryReservationPort` /
  `inventory.reservation` in
  `crates/modules/rustok-inventory/contracts/inventory-fba-registry.json`.
- Static and no-compile runtime evidence:
  `crates/modules/rustok-inventory/contracts/evidence/inventory-contract-test-static-matrix.json`
  and `crates/modules/rustok-inventory/contracts/evidence/inventory-runtime-contract-smoke.json`.
- Durable reservation diagnostic evidence:
  `crates/modules/rustok-inventory/contracts/evidence/inventory-reservation-owner-diagnostic-safety-source.json`
  and
  `crates/modules/rustok-inventory/contracts/evidence/inventory-reservation-owner-diagnostic-safety-source-review.json`.
- `scripts/verify/verify-inventory-admin-boundary.mjs` locks the native
  core/transport/UI split and absence of pre-FFA/GraphQL admin paths.
- `scripts/verify/verify-inventory-admin-native-error-safety.mjs` locks mounted
  static public envelopes and private owner-cause diagnostics without claiming a
  runtime pass.
- `scripts/verify/verify-inventory-admin-client-transport-error-safety.mjs` locks
  the final facade mapping, per-operation correlation context, safe request-shape
  diagnostics, and static `InventoryTransportError` text without claiming a
  runtime pass.
- `scripts/verify/verify-inventory-reservation-owner-context.mjs` and
  `scripts/verify/verify-inventory-reservation-local-context.mjs` lock bounded
  durable reservation admission, tenant-validation, request-shape, and local
  outcome diagnostics while preserving the exact owner calls and error returns.

## Open results

1. **Evolve locations, reservations, and availability as one owner contract.**
   Introduce any location or reservation semantics through inventory APIs and
   preserve explicit available/in-stock behavior rather than relying on legacy
   variant quantity.
   **Depends on:** the inventory persistence model and product variant contract.
   **Done when:** writes, reads, and public projections express the same
   location/reservation semantics with targeted integration coverage.

2. **Cover channel-aware availability edge cases.** Exercise backorder policy,
   missing/depleted levels, tenant/channel/locale context, and checkout/catalog
   visibility through the owner public-channel projection.
   **Depends on:** commerce checkout and storefront projection consumers.
   **Done when:** integration tests prove that cart, checkout, and storefront
   read models cannot diverge from `InventoryService` policy.

3. **Run the verification/CI evidence slice for `InventoryReservationPort`,
   durable reservation owner diagnostics, and admin native/client error
   safety.** Execute the remote-adapter contract and fallback profiles before a
   `boundary_ready` promotion; retain native-only admin transport unless a
   public parity contract is introduced. Execute the focused error-safety
   guards, compile the default/hydrate/SSR package, and retain mounted browser
   plus server-function failure evidence before promoting any source-only
   status.
   **Depends on:** a runtime-composed commerce consumer and remote adapter
   environment.
   **Done when:** deadline, idempotency, typed-error, degraded-mode, owner
   invocation, durable reservation diagnostic sanitization, client-facade
   sanitization, and mounted public-envelope evidence covers every published
   port operation and native admin endpoint.

## Verification

- `npm run verify:inventory:admin-boundary`
- `node scripts/verify/verify-inventory-admin-native-error-safety.mjs`
- `node scripts/verify/verify-inventory-admin-client-transport-error-safety.mjs`
- `node scripts/verify/verify-inventory-reservation-owner-context.mjs`
- `node scripts/verify/verify-inventory-reservation-local-context.mjs`
- `node scripts/verify/verify-inventory-port-diagnostic-safety.mjs`
- `npm run verify:ecommerce:fba`
- `cargo xtask module validate inventory`
- `cargo xtask module test inventory`
- Targeted stock mutation, reservation, public-channel projection, and
  checkout-facing invariant tests.

## Change rules

1. Keep stock, reservation, and availability policy in this module.
2. Update local documentation, `rustok-module.toml`, and commerce documentation
   with any inventory/checkout/channel contract change.
3. Update this status block and `docs/modules/registry.md` with an FFA/FBA
   boundary change.
4. Keep durable reservation diagnostics correlation-aware and shape-only; do
   not log complete port errors, raw context, reservation identities, external
   identities, exact quantities, or parser causes.

## Return-restock identity continuation (2026-10-31; source only)

The [Commerce source handoff](../../rustok-commerce/docs/implementation-plan.md#return-restock-identity-source-evidence)
and [accepted amendment](../../../../DECISIONS/2026-10-21-shipment-stock-port-and-return-restock.md#return-restock-identity-amendment-2026-10-31)
record the bounded saved Order SKU/quantity read, tenant/Variant/allocation proof, exact
existing-ledger replay and same-identity recovery. Native Inventory stock/receipt atomicity
is not atomicity with Order completion or Commerce. No new schema/receipt or historical
migration rewrite is introduced. Saved allocations are not reselected. Exact archived-location
replay remains read-only; fresh writes need an unarchived saved receiving location under the
existing storage guard, with sorted location locks before levels/receipts. Archived receiving
refusals park same-identity reconciliation rather than a storage retry or implicit relocation.

Source definitions cover request/owner/outcome scope, SKU-less versus missing tracking,
allocation ambiguity, retained terminal facts, replay conflict, overflow, batch rollback and
selected capability use. The task adds 33 Rust/23 MJS regression definitions across owners,
all unrun; source syntax/guards/formatting do not establish Rust types, SQL or runtime.

- [x] Publish and compose the mandatory saved-binding read and native restock identity contract.
- [x] Preserve original projection semantics, immutable owner facts and bounded diagnostics.
- [ ] Execute compilation, regressions, PostgreSQL/SQLite locking/rollback/restart and mounted/
      remote evidence. No module readiness or Product step-8 completion is claimed.
- [x] Implement a separate bounded shipment/cancel/reopen native provenance source contract;
      see the continuation below. This return-identity slice still proves no historical movements.
- [ ] Validate shipment/return overlap and stock event/outbox/Index convergence; no automatic
      backfill, compensation, identity rotation or metadata repair is authorized.

## Shipment-stock provenance continuation (2026-11-01; source only)

The [Commerce handoff](../../rustok-commerce/docs/implementation-plan.md#shipment-stock-provenance-source-evidence)
and [owning ADR](../../../../DECISIONS/2026-10-21-shipment-stock-port-and-return-restock.md#shipment-identity-and-native-movement-provenance-amendment-2026-11-01)
describe Inventory's bounded original-allocation/proof/arithmetic commands. F remains the
consumer/lifecycle owner and C composes selected saved Order facts before peer effects.
`inventory_shipment_stock_proofs` is private native provenance, not a second return receipt.

- [x] Implement original tenant/Variant/allocation/location proof, checked ship/restore/reconsume,
      global-key preparation probes with rollback, deterministic serialization and conservative
      return overlap exclusion. Unknown historical progress is never converted to native proof.
- [x] Register only additive `m20261101_000025_create_shipment_stock_proofs`, with no applied
      payload/global return-item PK rewrite or backfill; nonempty down refuses.
- [x] Deduct elapsed lock/read time before proof/stock writes, between batch writes and before
      return; preparation still rolls back on expiration. F keeps the remaining budget at its final
      stock/receipt commit gates. These are phase checks, not database statement timeouts.
- [ ] Compile and execute 16 Commerce physical, 22 leaf F, 7 C recovery/pagination, 7 I scope/
      budget, 4 focused internal F and 2 HTTP context definitions. All 58 Rust definitions and the
      companion's 30 Node cases are unrun; no runtime result is claimed.
- [ ] Coordinate I025 rollout with F's forward-only F121 provider-admission correction after
      F120; drain old stock/provider writers first. Both new migrations remain unexecuted.
- [ ] Execute migration, PostgreSQL/SQLite lock/contention/rollback/global-collision, carrier,
      mounted and remote-owner evidence. Deadlines are phase budgets, not SQL statement timeouts.
- [ ] Complete unpaid-return eligibility, inspection top-ups and event/outbox/Index convergence.

No readiness promotion or Product step-8 completion follows from source guards/formatting.

## Native stock outbox continuation (2026-11-01; source only)

- [x] Reuse the canonical registered root invalidation from I, in F's stock/proof/progress
      transaction and I's own returned-stock/receipt transaction. Required publication errors
      propagate and require rollback; no C/host publisher or direct broker call was added.
- [x] Retain already tenant-proved Product bindings; bound aggregate snapshots and refuse
      foreign/missing location ownership and nonrepresentable v1 global availability. Preserve
      global descriptive before/after semantics, including equal-availability shipments and
      shared snapshots across changed locations; no event movement accounting or stock lease.
- [x] Keep preparation, exact receipt replay, explicit SKU-less and no physical change free
      of publication/new outbox dependencies; only newly admitted return receipts create events.
      Preserve current human UUID or `None` for system/service, without provider/claims payloads.
- [x] Harden unconditional canonical root/typed Outbox inserts against zero-row false success;
      its separate correlated write-once conflict path is unchanged.
- [x] Trace existing Search invalidation to authoritative Product/stock refetch. No generic
      Index, relay durability or reservation-write convergence is inferred from that source trace.
- [ ] Compile and execute 16 additional focused Rust and 10 Node mutation definitions. They
      are registered source only and all unrun; the earlier 58 Rust/30 Node packet stays unrun.
- [ ] Execute PostgreSQL/SQLite snapshots, ownership, representability, suppressed/missing
      outbox, late F rollback, exact replay, contention and actual relay/Search delivery scenarios.
- [ ] Verify source-wired reservation notification delivery and finish generic Index plus
      consumer restart/lag recovery;
      unpaid-return admission and partial inspection top-ups remain separate policy/work items.

**Focused execution evidence (2026-12-19).** The maintainer ran the three
scenarios below at [tested `main` (`eb5f65df87`)](https://github.com/RusTokRs/RusTok/commit/eb5f65df87fcd10a9f0ceccc3d5b374766c6b375).
All exited 0: the Commerce pre-commit outbox refusal on SQLite, the Commerce
commit-time refusal on an isolated PostgreSQL 16.13 database, and the named
Product Search scenario on the same PostgreSQL version. Only these cases were
confirmed; the broader checklists above remain open.

The Commerce fixture `return_outbox_refusal_rolls_back_and_lost_reply_replays_once`
refuses the late outbox write, then retries the same return item after rollback. It
discards the committed reply and checks that a new adapter reports the item as
already restocked without changing the receipt, stock or stock events. This
exercises the Inventory transaction on SQLite, not a process restart or atomicity
across Order.

```sh
cargo test --locked -p rustok-commerce --features server --test order_inventory_reservation_test \
  return_outbox_refusal_rolls_back_and_lost_reply_replays_once
```

The opt-in PostgreSQL fixture uses a [deferred constraint trigger](https://www.postgresql.org/docs/16/sql-createtrigger.html)
on the outbox to reject the commit, rather than failing an INSERT before commit.
A [sequence advance](https://www.postgresql.org/docs/16/functions-sequence.html)
survives rollback and confirms the deferred check fired. A separate
connection inspects stock, the return receipt and outbox rows after rollback.
The same identity can then commit and replay without another stock movement or
event. This is a local Inventory test, not an Order/Inventory distributed transaction
or a broker delivery check.

```sh
RUSTOK_COMMERCE_TEST_POSTGRES_URL='<disposable PostgreSQL URL>' \
  cargo test --locked -p rustok-commerce --features server --test order_inventory_reservation_test \
  postgres_return_commit_refusal_rolls_back_and_replays_once -- --ignored
```

See the [native API](../CRATE_API.md#native-stock-outbox-2026-11-01-source-only),
[source evidence](../contracts/evidence/native-stock-outbox-source.json) and
[owning amendment](../../../../DECISIONS/2026-10-21-shipment-stock-port-and-return-restock.md#native-stock-outbox-continuation-2026-11-01).
`npm run verify:inventory:stock-events` is a read-only source check. For
`inventory.updated`, it follows the tenant and Product identity through the
Search projection driver to Product's transaction-bound Inventory read. The
event quantities do not drive stock arithmetic in Search. No direct stock SQL in
Search is required. This check does not verify broker delivery, runtime
convergence or Product step-8 readiness. The companion mutation tests remain
maintainer-run via `npm run test:verify:inventory:stock-events`.

The [named Product Search PostgreSQL fixture](../../rustok-distribution/tests/product_linked_target_availability_equivalence_postgres.rs)
exercises an Inventory owner write through the SQL Outbox and the acknowledged
local Search listener. It refuses the French Search write after the English copy
has committed and checks that the original event remains pending. With a fresh
relay and listener, it checks that the same event is acknowledged after both
copies converge. After restock, two late copies of the old stockout notification
must not undo the current owner stock. The passing run covers the local SQL Outbox
and a restarted listener and relay in the fixture, not Iggy, a process crash, or
atomic replacement across locales.

```sh
RUSTOK_INDEX_TEST_DATABASE_URL='<disposable PostgreSQL URL>' \
  cargo test --locked -p rustok-distribution --features mod-pricing,mod-inventory,mod-region \
  --test product_linked_target_availability_equivalence_postgres \
  product_search_rebuild_and_events_use_real_catalog_facts -- --ignored --exact
```

## Anonymous quantity reservation release (2026-11-01; source only)

Status: **source implemented / uncompiled / tests and runtime unexecuted**. This corrects a
prerequisite discovered while tracing reservation notifications; it does not close that tail.

The old quantity release independently drained arbitrary reservation rows and warehouse levels,
so a release could affect a different location or another consumer's identity receipt. It is
replaced by one private bounded Inventory plan, not a new public reservation capability. See the
[owner API](../CRATE_API.md#anonymous-quantity-reservations-2026-11-01-source-only) and
[owning decision](../../../../DECISIONS/2026-03-25-commerce-module-split-product-pricing-inventory.md#anonymous-quantity-reservation-release-2026-11-01).

Source changes:

- select only positively proved native anonymous rows; refuse terminal/contradictory history,
  explicit Cart/Order/line selectors and missing/foreign/duplicate original level bindings;
- bound unkeyed pool materialization to 4096+1 and refuse new anonymous rows at capacity, without
  capping/materializing keyed consumers' claims; aggregate all claims at affected locked levels;
- shared native item lock, complete pre-write plan, exact-one conditional row/level updates and
  transaction rollback for a suppressed write or an unrepresentable final signed quantity;
- preserve metadata and original locations, valid negative `continue` availability and read-only
  zero operations; no new receipt, migration, schema/digest, backfill or automatic reconciliation;
- synchronize native operator labels/Fluent bundles and FBA matrices. Existing SDK/native paths
  delegate to the same owner. No new Next.js mutation/GraphQL fallback is invented.

Evidence: [source record](../contracts/evidence/quantity-release-source.json). **27 Rust definitions
(14 pure, 13 persistence) and 10 Node source-guard definitions are uncompiled/unrun.** The
suppressed-update and suppressed-insert fault definitions are explicitly SQLite fixtures. PostgreSQL/SQLite contention,
locking/rollback, MySQL aggregate decoding, native/remote/UI and deployment behavior are unproven.
Static syntax/format/source checks are supplementary, never execution proof; see the evidence
record for actual statuses and the missing-Cargo architecture gate.

The subsequent [reservation-fact continuation](#reservation-fact-delivery-continuation-2026-11-01-source-only)
now wires the quantity-free Inventory family, current context, canonical transactional publisher,
acknowledged Memory/Iggy-local delivery and explicit Search refetch in source. `InventoryUpdated`
v1 remains unchanged and cannot be used to clamp or prohibit valid negative backorders.
Canonical Rust digest admission, real transport/SQL/restart/lag evidence and generic Index remain
open; no Product revision/refresh-ledger impersonation is permitted. Product step 8 is incomplete.

Maintainer-only regression commands (not executed by the agent):

```sh
cargo test --locked -p rustok-inventory --lib services::inventory::reservation_release::tests
cargo test --locked -p rustok-commerce --test inventory_service_test quantity_release
node scripts/verify/verify-inventory-quantity-release.test.mjs
```

Read-only source guard: `node scripts/verify/verify-inventory-quantity-release.mjs`. Historical
migration bytes and prior physical-stock/adoption evidence must not be rewritten or promoted.

## Reservation fact delivery continuation (2026-11-01; source only)

Owner contract: [reservation invalidation facts](../CRATE_API.md#reservation-invalidation-facts-2026-11-01-source-only).
Decision: [Inventory fact ownership](../../../../DECISIONS/2026-03-25-commerce-module-split-product-pricing-inventory.md#reservation-invalidation-facts-2026-11-01)
and [acknowledged existing-bus delivery](../../../../DECISIONS/2026-07-17-sealed-typed-event-families.md#acknowledged-local-contract-listeners-2026-11-01).

Source work (not execution evidence):

- [x] Add sealed quantity-free `InventoryReservationEvent::Changed` v1; preserve root wire.
- [x] Forward current `PortContext` from quantity ports/authenticated native calls; keep saved
      metadata out of actor construction and preserve replay/zero/adoption publication-free paths.
- [x] Couple one fresh fact to admitted positive counter/receipt effects and checked result,
      through the host-selected Events publisher on the same transaction. Count receipt writes exactly.
- [x] Share bounded checked signed availability across identity and quantity responses; no
      per-level saturation can disguise an unrepresentable result as committed success.
- [x] Extend existing Core EventHandler/dispatcher/bus/Memory with lifecycle-owned bounded awaited
      sealed delivery; propagate startup and handler errors, retaining root best-effort behavior.
- [x] Wire unchanged-envelope primary-first/local-ack fanout for `outbox_iggy`, plus durable
      artifact subscription projection and explicit Search family consumption on both profiles.
- [x] Serialize Search PostgreSQL product upsert/rebuild/delete before fresh reads using one
      tenant product-scope transaction lock and READ COMMITTED; widen availability subtraction.
- [x] Add source guard/FBA assertions and **34 Rust/10 Node regression definitions**, all unrun.

Remaining gates (not waived by source checks):

- [ ] Canonical Rust digest generation/admission on the full current tree, preserving existing
      pending families. No handwritten generated artifact; Cargo/rustc unavailable here.
- [ ] Compile the changed Rust API/runtime surfaces and run scoped regression sources.
- [ ] Prove PostgreSQL/MySQL mutation/locking/rollback and exact-one effects on actual backends.
- [ ] Prove PostgreSQL duplicate/reordered Search refetch, concurrent rebuild/delete, startup,
      local failure after Iggy send, real remote receive/cursor ACK, relay/restart/lag and DLQ.
- [ ] Prove artifact exact/wildcard source dedupe and worker delivery on a real backend.
- [x] Author the selected Inventory native source/revision/consumer and generic bounded replay
      worker without inventing a Product revision (source only, uncompiled/unrun; current section
      above). Search direct-table refetch remains separate and does not certify sellability.
- [ ] Integrate original-job failed/cancelled recovery and failure-only bounded retry/backoff;
      execute and admit min-version/stale/inbox/ACK/restart/backend evidence before cutover.
- [ ] Complete native/mounted/remote/deployment and full downstream Product step-8 verification.

[Source packet](../contracts/evidence/reservation-events-source.json) records actual check results
and maintainer-only test commands. Read-only guard: `npm run verify:inventory:reservation-events`.
The companion `npm run test:verify:inventory:reservation-events` is deliberately **not run**.
Earlier anonymous/physical/adoption evidence remains historical, not upgraded runtime evidence.

Source-history static handoff: 24 direct read-only verifiers, 19 passing and five byte-identical
to the hash-proven dirty task entry; no claim about clean main. Scalar and tree-sitter cover 19
changed Rust files; four MJS syntax checks, five JSON parses and nine Prettier checks pass.
These are not typing/SQL/runtime or regression execution. The packet records exact failure
codes/hashes and preserved historical migration/digest evidence. Native status/read APIs also
use the core budget helper; live scan is not an absence or commit-order certificate.
