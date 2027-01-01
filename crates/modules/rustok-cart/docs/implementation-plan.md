# Implementation plan for `rustok-cart`

Last reviewed: 2026-08-01

## Commerce native Cart root removed

Commerce normal/build dependencies now contain `rustok-cart-ports` only;
native Cart is a development dependency for explicit embedded fixtures.
The GraphQL storefront mutation diagnostic decorator and query read boundary
use the defining public Cart response type directly, without spoofing a
native Cart crate alias. The shared defining validator refuses substituted
tenant/Cart identity or foreign nested Cart ownership before the consumer
projects a response or starts a subsequent operation. Create also verifies
the returned customer binding. Existing typed error envelopes and guest
capability admission remain unchanged.

The host records the optional selected `CartStorefrontPort`; explicit
withdrawal or missing Cart masks old registrations. Mounted GraphQL/HTTP
admission fails when the mandatory selected capability is absent; raw GraphQL,
native checkout and Cart storefront respect the same selection without
constructing an owner locally. No new persistence or alternate executor.
Locked normal/build Commerce graph excludes Cart in both standard and
marketplace-financial profiles. The only Commerce owner root left is historical
Flex DDL. The aggregate Commerce storefront also removes its unused direct
native Cart dependency, retaining the Cart-owned UI transport. Canonical inventory: **71 owners / 44 ports / 97 public / 8 owner-root**.

Verification: 727 scoped Rust cases passed (two ignored), including mounted
GraphQL substituted-Cart rejection before mutation and stale-bare selection
masked by explicit withdrawal in mounted GraphQL/HTTP and raw GraphQL.
All 167 source regression fixtures, focused selected Cart GraphQL/query/HTTP
and native storefront guards, strict Cart FBA and remediation passed.
Locked standard and marketplace-financial normal/build inverse dependency
graphs exclude native Cart; admin SSR also excludes it. The aggregate
storefront retains only its Cart-owned UI package direct edge. Locked
marketplace-financial production server and host selection regression test
target compilation passed (existing unrelated Product Flex warnings only);
host regression target was compiled, not executed.

## Selected Cart promotion contract in GraphQL and admin SSR

The host selects the existing defining `CartPromotionPort` once from the
Cart owner, or an explicitly supplied adapter. Optional withdrawal and
missing Cart module mask stale selections. GraphQL and native admin SSR both
call the same bounded public consumer; neither reconstructs a native Cart
shipping/Region/Tax runtime. The preview returns exact tenant, Cart,
promotion scope, source and requested amount proof in the defining package,
and the shared consumer rejects a substituted preview or write result.
The preview wait and command wait are bounded by the context deadline.
A failed or uncertain command is not automatically replayable, since this
contract does not yet publish durable cross-request receipts. Each GraphQL
invocation has a distinct key and actual authenticated actor. The admin
SSR adapter checks exact tenant/actor scope and maps untrusted selected-owner
error messages to static text without logging raw provider codes.

The SSR direct dependency is now `rustok-cart-ports`; native Cart is only an
explicit dev fixture in that package. The non-SSR module retains client
server-function signatures, not a second unreachable server implementation.
Its four original promotion tests are moved to the real SSR module, with
a withdrawal case. Commerce still has native Cart storefront GraphQL
adapters, so locked table counts remain 71 owners / 44 ports /
97 public pairs / 9 owner-root pairs. No external deployment or PostgreSQL
acceptance is claimed.

Verification: 732 distinct scoped Rust cases passed (two ignored): 727
Cart/Commerce cases and five actual SSR promotion tests. Previously unreachable
fixture tests now run against the actual SSR entry point with the registered
Fulfillment translation-journal migration. 164 source regression fixtures,
focused owner/client/native transport guards, strict Cart FBA, architecture
and remediation passed. Locked marketplace-financial server library and
host test target compiled; the host regression was not executed. Hydrate WASM
compiled. The broad domain runtime-smoke guard retains the pre-existing
Inventory invocation-trace drift; no broad green result is claimed.

## Checkout shipping read carrier cutover

Commerce storefront checkout now carries only the host-selected
`ShippingOptionReadPort` from the public Fulfillment binding. Native
Cart shipping/Region/Tax composition remains in the Cart owner and is used
through selected admission, rather than being reconstructed by checkout.
Mounted REST, GraphQL and native storefront select the same public read
runtime; an explicit absent binding masks stale registered readers. The
checkout planner requires the shipping reader at construction alongside
the selected Cart, Product and Inventory reads; no default native Cart
carrier or later shipping setter remains. The HTTP runtime no longer
stores `CartShippingRuntime`. Selection is independent of Cart write
admission and does not grant a new Cart, Region or Tax authority.
The regression invokes a selected external-style reader without owner
tables and proves withdrawal does not call it or a stale bare binding.

The remaining Cart root dependency includes admin promotion and storefront
GraphQL adapter paths. Native owner composition remains in the host.
Locked inventory remains 71 owners / 44 ports / 97 public pairs /
9 owner-root pairs. No external deployment or PostgreSQL claim.

Verification: 723 scoped Rust cases passed (two ignored), including the
selected shipping refusal/withdrawal and existing mounted REST and GraphQL
checkout paths. All 158 source-regression fixtures, focused checkout
shipping/Region/Tax and Fulfillment storefront guards, strict Cart FBA,
architecture/table and remediation checks passed. Locked marketplace-financial
production server library check passed (only pre-existing Product Flex warnings).

## Portable atomic checkout handle and selected admission

The defining Cart ports package now owns the existing pricing callback
and plan types, opaque `AtomicCartCheckoutHandle`, atomic lifecycle binding,
admitted Cart binding and `StorefrontCheckoutAdmissionPort`. The guarded
native Cart implementation is private; the obsolete unbound factories and
the handle's native shipping/service escape are removed. The retained bound
owner still prepares once under the durable checkout lease and materializes
the exact owner response. No hash, pricing or lifecycle algorithm is changed.

The server composes admission from the selected native Cart runtime, preserving
explicit optional withdrawal and installed-module admission. Mounted REST/
GraphQL and the native staged workflow use the selected capability. Commerce
cannot recreate Cart from its local database when admission is unavailable.
The admitted response must match exact tenant/Cart before buyer linkage or
binding, and the returned handle must name that Cart. After prepare and on
completed reads, the shared portable validator checks scope, status/locked
coherence, snapshot totals and retained hash presence. A substituted
prepared response after a possible owner write parks the operation for manual
reconciliation rather than checkpointing the wrong Cart or automatically
releasing a lock that was not proven. Exact completed recovery remains read-only.

The remaining native Cart shipping/region/tax host runtime composition, general
storefront/promotion transport adapters and guest capability utilities are
distinct follow-up cuts. Locked declaration counts remain 71 owners /
44 ports / 97 public pairs / 9 owner-root pairs. No independent deployed Cart
or PostgreSQL acceptance is claimed.

Verification: 726 distinct scoped Rust cases passed (two ignored), including
32 native Cart unit, 69 Cart integration, two concurrency, one lifecycle,
10 portable, 420 Commerce unit, 38 checkout, 56 mounted transport, 92 GraphQL
and three remote consumer cases. New GraphQL withdrawal refuses admission
before the journal; substituted native prepare proof parks at created with
no Order/Payment binding. Actual Cart fixture checks substituted identity and
inconsistent locked state. 132 source mutation fixtures and focused Cart,
Commerce, architecture/table, strict FBA and remediation gates passed.
Marketplace-financial production server compilation passed (existing Product Flex warnings only). All three real server Cart/Fulfillment host integration tests passed, including default native selection, exact selected external capability, explicit withdrawal precedence and missing Fulfillment behavior.

## Selected native Cart checkout transaction participant

`rustok-cart-ports::CartCheckoutTransactionPort` defines both existing native
checkout transaction operations: exact line binding for reservation planning
and failed-checkout settlement. Its associated transaction type is supplied by
the host. The private Cart implementation borrows that transaction, requires
the internal service/system claim and scoped context, and retains all original
row locks and state transitions. There is one Cart owner implementation;
no independent transaction or RPC can substitute for this capability.

The server selects the capability explicitly (including optional withdrawal),
and mounted REST/GraphQL plus the staged checkout, compensation and sweep
carry that selection. A fresh checkout or compensation with no selected
participant cannot perform new owner effects. Existing completed replay and
an already stored Inventory intent under the current execution lease remain
readable without a live read. New reservation planning uses the exact tenant,
operation, Cart, line, variant and quantity proof within the fenced Commerce
transaction. A foreign or inconsistent proof produces no new intent. Cart
settlement still runs after the lease CAS and before the shared commit; the
returned exact scope and previous/current status are validated, with rollback
of Cart, journal and admission Outbox on rejection or timeout. No native Cart
service/error imports remain at these two consumer sites.

The Cart host runtime, atomic prepare handle, transport adapters and guest
authorization boundary are distinct remaining cuts. Declaration counts remain
71 owners / 44 ports / 97 public pairs / 9 owner-root pairs. Independent
deployed Cart and PostgreSQL acceptance are not claimed.

Verification: 725 distinct scoped Rust successes (two ignored), including three SQLite migration reconciliation smoke cases, 420
Commerce library, 37 checkout, 56 mounted transport, 92 GraphQL and three
remote consumer cases. The mounted withdrawal regression verifies zero
Payment/Order/journal effects; exact retained intent replays without a reader.
A substituted line proof creates no intent, and a substituted settlement
response after a native Cart write rolls Cart, journal and admission Outbox
back, followed by successful exact recovery. All 112 source mutation fixtures,
focused compensation and Cart source guards, strict Cart FBA, architecture,
table and remediation checks passed. The marketplace-financial production
server library compiled (existing Product Flex warnings only); all three
narrow migration reconciliation smoke cases passed.

## Cart identity and marketplace snapshot public selection

The checkout journal no longer constructs a native Cart identity reader from
its own database. Fresh operation admission requires an explicit defining
`CartCheckoutIdentityReadPort`, the same internal claim, exact tenant and
Cart identity and a bounded two-second wait. Unbound or unavailable readers
refuse new operations before a payment stamp, lease or journal/outbox write.
Retained matching operation replay remains independent of live Cart access.

The marketplace read and command requests and traits live in
`rustok-cart-ports`. The unused duplicate list request was removed. The
native admitted Cart checkout binding supplies both the identity reader and
the marketplace snapshot reader together with the existing atomic handle.
Commerce passes the reader explicitly to its only plan builder; no local
snapshot factory or interchangeable setter remains. The read response proves
tenant and Cart ID even for empty results. The shared portable validator
rejects excess, duplicate and foreign line identities before adoption, and
Commerce bounds the read to the advertised deadline. The owner still performs
the same scoped storage read; its command and transaction authority is unchanged.

This is one native composition cut, not independent deployed Cart acceptance.
The selected host runtime/atomic handle and borrowed transaction participant
cut remain open. The locked declaration table remains 71 owners / 44 ports /
97 public pairs / 9 owner-root pairs.

Verification: 724 distinct scoped Rust cases passed, including native Cart,
portable Cart, 420 Commerce library, 37 checkout, 55 transport (two ignored),
92 GraphQL, three remote consumer cases and three SQLite migration reconciliation smoke cases. The actual plan builder rejected
a substituted empty scope and a stalled Cart provider with the typed timeout.
The scoped admission regression refuses a new operation without any reader
and replays the stored operation without a reader. All 112 source mutation
fixtures, focused source guards, strict Cart FBA, architecture/table and
remediation checks passed. The actual marketplace-financial server production
library compiled (unrelated existing Product Flex warnings only), and the
narrow SQLite migration reconciliation smoke passed all three cases.
PostgreSQL/deployed-profile acceptance is not claimed.

## Single guarded Cart checkout/promotion execution

The direct `CartService` implementations of public checkout and promotion
traits and their independent raw factories are deleted. The existing guarded
Cart owner/lifecycle and promotion implementations remain the native
authorities; registry/source smoke now points to those actual implementations.
The older mutation-capable checkout snapshot trait, concrete adapter and
unused complete-snapshot request are deleted. Its bounded read-only
snapshot materialization and canonical hash remain internal to the atomic
handle. Preparation materializes the exact native owner response directly,
not a second read that could race a concurrent release; no projection
hashing rules are changed.

The admitted atomic handle is the sole bound checkout prepare path after the
durable journal lease. The bound lifecycle adapter can only adopt an
already-prepared checkout; direct begin without a prepared snapshot fails
closed rather than calling another preparation path. Bound context is
immutable even before preparation, with storefront context changes using
the existing guarded command. The cached prepared snapshot proves exact
tenant and cart before returning ownership or lifecycle state; a mismatch
is classified as not found, never exposes another tenant's snapshot. The
actual Cart integration scenario exercises a planless invalid price basis,
locked recovery, bound begin refusal and all three cross-tenant cached
reads/prepares. Owner error diagnostics are bounded; release uses
the existing Cart release transition rather than the deleted snapshot
adapter's abandonment path.

The older native domain lifecycle fixture APIs remain for direct owner
transaction tests. Selected host runtime, checkout identity, marketplace
snapshot read and borrowed transaction participants are distinct follow-up
cuts. Locked declaration inventory stays **71 / 44 / 97 / 9**; native Cart
root is not yet gone.

Verification: 717 distinct scoped Rust tests passed (two ignored), including
32 Cart owner unit, 69 Cart service, two concurrency, one lifecycle serialization,
10 portable Cart, 419 Commerce unit, 37 checkout, 55 mounted selected transport,
and 92 GraphQL parity cases. All 129 source and registry regression fixtures
passed, including nine canonical checkout source mutation checks and 78
bounded public-error regressions. The focused Cart promotion/read/checkout
guards, strict Cart FBA, declaration table, architecture and remediation
checks passed. Marketplace-financial server production library compiled.
The separate global ecommerce registry/runtime-smoke verifiers still report
the known Inventory contract/trace drift. Unrelated Forum merge conflicts
were not modified; no PostgreSQL or deployed-profile acceptance is claimed.


## Cart portable pricing observation and read/write definitions

The existing serialized pricing observation is now defined in Cart ports,
including exact purpose, stored context, line identity and quote inputs,
duplicate/quantity/money checks and the original guest fingerprint. Binding
authorized guest evidence does not rebase contents or the update witness.
The sole native Cart lock adapter reads existing Cart row(s) and supplies
their exact typed projection to the shared proof. Removal remains a
target-line observation and cannot authorize a priced mutation. No lock,
tax/shipping transaction, pricing authority or guest admission semantics
are moved out of the owner.

The canonical money implementation and its tests move intact into the
storage-free `rustok-money` platform kernel leaf, per the amended
[canonical money owner ADR](../../../../DECISIONS/2026-10-07-canonical-money-owner.md).
Native `rustok-core::money` reexports it; Cart ports use the leaf directly,
without a duplicate currency table or Core/SeaORM dependency. The existing
Cart storefront, checkout lifecycle and promotion traits and their requests
are defined once in Cart ports; Commerce consumes those types directly.
Native execution is unchanged; the existing direct CartService checkout/
promotion implementations and older snapshot adapter must be consolidated
with guarded/atomic composition before final root removal. Host runtime and
transactional settlement participants still require the next owner cut.
Locked declaration counts remain 71 owners / 44 ports / 97 public pairs /
9 owner-root pairs.

Verification: 719 scoped Rust cases passed (two ignored): 32 native Cart
unit tests, 69 Cart integration tests, 10 portable Cart cases (including
guest evidence no-rebase and wire round trip), 419 Commerce unit, 37
checkout, 55 transport, 92 GraphQL and all five unchanged money kernel tests.
All 42 Cart/registry source mutation cases, focused owner/read/promotion
guards, strict FBA, architecture and declaration table, remediation and
ADR governance passed. Marketplace-financial server production library
compilation passed. The broad ecommerce registry check retains the
pre-existing separate Inventory retirement execution-profile mismatch.
Unrelated parallel Forum merge conflicts were not modified; no global
diff-clean or PostgreSQL/deployed-profile acceptance is claimed.

## Cart defining portable DTO and hypothetical context cut

Existing Cart wire DTOs, typed status/fulfillment requirements, marketplace
line shapes, prepared-checkout snapshot, pricing updates, scope and complete
pricing plan now live in the existing `rustok-cart-ports` package. Owner
runtime reexports the same definitions rather than maintaining copies.
The pure context normalization, delivery-group identity and selection patch
are moved together, so Commerce's hypothetical quote and native Cart's
locked context transaction share the same semantics. The projection never
recalculates saved money or acknowledges a write; explicit selection clear,
group matching, overlap refusal and bounded validation remain intact.
Unknown lifecycle status fails closed with a portable validation error, mapped
at the native boundary. Commerce production callers import the defining DTOs.
Native Cart read/write traits, pricing guard locked validation, host runtime
composition and borrowed transaction participants are distinct remaining cuts.
Locked declaration counts remain 71 owners / 44 ports / 97 public import pairs /
9 owner-root pairs; Cart root is not yet removed.

Verification: 713 distinct scoped Rust cases passed (two ignored), including
35 native Cart unit cases, 69 Cart integration cases, six portable DTO/context
tests, 419 Commerce unit cases, 37 checkout, 55 selected transport and 92
GraphQL parity cases. All 17 Cart source mutations and focused atomic
context, priced-write, GraphQL/pricing and fulfillment-requirement guards
passed. Strict Cart FBA, declaration table, dependency architecture and
remediation gate passed (the latter evaluated the moved tests in a temporary
Git index without altering the working index). Marketplace-financial server
production library check passed. The broad lifecycle source verifier still
has five unrelated obsolete Fulfillment admin command markers; Cart markers
pass. No new PostgreSQL/deployment acceptance is claimed.



## Atomic context Pricing adoption (2026-10-31)

Ordinary bounded continuation on the same assigned branch/base, not audit execution or a
readiness promotion. The previous three buyer context paths committed context before separate
Pricing IO/adoption; checkout also considered new context before recovery, and the snapshot
adapter split lifecycle/context writes.

The downstream Inventory adoption continuation also synchronized the existing Cart FBA declarations
and static matrix: complete context assertions are retained on both context commands, and locked
pricing-observation assertions on all four priced line operations. All fourteen Cart cases remain
`static_locked_runtime_pending`; this is declaration consistency, not new execution evidence.

### Current owner implementation

- One `CartContextUpdateRequest` replaces both former context DTO names without compatibility
  aliases. Actual providers, guarded adapters, checkout and repository-owned fixtures consume it.
- Owner-normalized hypothetical target and original pre-projection observation remain separate.
  `Reprice` requires exact target scope and complete original line-ID/quantity coverage; the
  shared batch adopter validates all coverage/duplicates/unknown rows/quantities/money before
  line writes. Context, pricing adjustments, marketplace projection and existing shipping/tax/
  totals commit in the same Cart transaction. Post-commit read failure is still not a receipt.
- `Preserve` is explicit checkout/materialization semantics, not an unavailable-price fallback.
  Nonempty Cart currency/region/channel pair/locale may not change without a complete plan.
  Country is correlated but feeds current tax/shipping: Pricing has no country selector. Empty
  carts have no unit-price basis. Buyer storefront providers require `Reprice` even when empty.
- Both persisted/hypothetical shipping patches use one owner interpreter. Null scalar clears a
  single group, `Some([])` clears all groups, missing vector preserves group state and overlapping
  resolved groups refuse. REST/GQL no longer synthesize an old vector over explicit scalar null.
  Country/null is retained; an explicit region cannot silently accept another region/country.
- Context is active-only. Direct CheckoutService recovers completed/checking-out first and skips
  already-current context after atomic preparation. A frozen atomic adapter refuses context writes;
  snapshot preparation delegates to existing atomic owner prepare. Planless preparation verifies
  its effective preserved unit-price basis and is bounded to 1024 observed lines.
- Commerce batches by expected parent plus per-line quantity, deduplicates variants per group,
  chunks at Pricing's 256 bound and correlates count/order/UUID/parent/context/price presence under
  one inherited price-operation deadline. There is no stored-price, single-read or local-provider
  fallback. All three buyer paths and native payment preparation use this shared command builder.
- Native shipping requires the admitted request/principal/claims and resolves saved Cart Channel
  through its owner, never a page slug or fabricated request. Outer buyer/cart DTOs are unchanged.
- Source guards were migrated to the real shared adopter/atomic prepare; old compatibility quantity
  assertions now fence the live shared workflow. A real compatibility diagnostic Debug that retained
  private typed error text was corrected to a consuming redacted projection.

**20 Rust and 8 MJS new regression functions are source only and unrun.** They cover complete
adoption/refusal/rollback, stale/purpose/lifecycle fencing, frozen recovery, null/group overlap,
selected batch capability and correlation, per-line tiers/dedup/chunking, inherited timeout,
country membership, checked money and diagnostic redaction. Cargo/rustc are unavailable; the
maintainer runs tests. Existing FBA/FFA/runtime evidence statuses are not advanced.

Read-only source gate: `node scripts/verify/verify-cart-context-pricing-atomicity.mjs`.
See [Commerce details](../../rustok-commerce/docs/implementation-plan.md#atomic-cart-context-adoption-2026-10-31)
and the [owner API](../CRATE_API.md#atomic-context-and-pricing-adoption-2026-10-31-source-continuation).
Source formatting/guard/link/call-shape results are recorded separately from compilation and runtime.

No schema/historical migration, storage deletion, new revision/receipt/outbox protocol, price/stock
hold, distributed transaction, automatic retry or mutation-key rotation is added. SQL contention,
remote/unsupported profiles, native/browser/mounted authorization/cookie transitions and downstream
Order/Fulfillment/Inventory/Index convergence remain maintainer/step-8 gates. The prior formal
Cargo/remediation blockers below are not waived by this source continuation.

### Executed scoped context source evidence

- **36 Rust files** pass Tree-sitter syntax parsing and idempotent Scalar rust-fmt 0.3.0 formatting
  (edition/styleEdition 2024). This does not establish compilation/types/lifetimes/features.
- **44/44 scoped read-only source entrypoints** pass after final formatting. The separate canonical
  `verify-rust-constructor-arity.mjs` also passes across **6148 sources**. No test or policy-model
  runner was invoked.
- **6221 Rust sources** were inventoried; **42 matching sources** were parsed for **34 targeted calls
  and 62 constructors**, including five macro-contained constructors, with zero scoped arity/
  required-field errors. The new selected-Pricing probe's eight method signatures match the owner
  trait in source. Both former context DTO names have no executable Rust references. None of this
  resolves Rust names, generics or types.
- Node syntax checks pass for **11 affected MJS files**, including the unexecuted regression
  companion; Prettier 3.7.4 format checks pass for those and two JSON source-evidence artifacts.
  Cart matrix cases retain `execution_status: static_locked_runtime_pending`; the smoke descriptor
  remains `executable_no_compile`, not runtime certification.
- **336/336 local file-link targets in 16 synchronized documents** resolve, as do all 24 new dated
  owner/API/Commerce source-heading references. General historical anchors are not certified.
- `git diff --check` passes. The assigned branch/HEAD/local-main refs remain unchanged; no branch
  switch, commit, integration, schema/history rewrite or stored-data deletion occurred here.

The canonical scoped remediation gate was attempted without bypass flags. It **rejects** quoted
Rust-file inclusion markers in pre-existing JS source checks and an explanatory plan line in the
cumulative diff, rather than new Rust inclusion code. These before-images predate this context
slice; the gate was not edited/disabled to claim a pass. The architecture dependency guard separately
fails because Cargo is absent. Clippy/Cargo checks, SQL/locking/concurrency and mounted/native/remote
runtime behavior are **not verified**. All **20 Rust / 8 MJS** new regression functions remain unrun.

The canonical `verify-docs.mjs` was also run. It fails on broader ADR registry/required-section drift,
stale module topology and missing links outside these synchronized documents (44 top-level reported
errors). No Cart-context link/anchor failure is reported. That repository-wide documentation gate
is not called passed or repaired by editing unrelated owners/audit ledgers in this bounded task.

## Priced quantity adoption (2026-10-30)

Ordinary Product step-8 continuation on `arena/71cd6d1f-rustok`, working base
`16cb22206ca19de8218f47a1056d946105c7b09f`. The observed local main ref is
`920c0e3f5c4bfb6698caedfbc683684f4c51fa0c`; this shallow checkout cannot resolve a merge
base. No branch change/rebase/integration or audit cursor is performed. The working source is
authoritative; existing FFA/FBA/runtime labels are not promoted by this uncompiled slice.

### Root causes and source corrections

- The public `OwnerCartPort` dropped the already-supplied add pricing guard. It now forwards
  it to the locked owner adoption path. The module import path re-exports the same admitted
  provider as the root; the duplicate raw `CartService` storefront implementation is removed.
- `CartPricingContextGuard` binds tenant/Cart, saved currency/region/channel/locale/country,
  customer/guest admission evidence, update witnesses and exact line identity/quantity/money/
  fulfillment inputs. Canonical money validation and checked totals are reused, not a second
  price engine. Priced observation queries admit 1024 lines plus a refusal sentinel; insertion
  at capacity refuses. A timestamp is an extra witness, not the sole material-input check.
- Explicit removal has a target-only purpose/observation and remains available to reduce larger
  or invalid-price historical carts. It cannot authorize priced writes. Decrement-to-remove
  binds the original target quantity rather than silently deleting a raced, larger quantity.
- Bulk updates explicitly carry quoted quantity. Duplicate, unknown/deleted and changed-quantity
  inputs refuse before any line/adjustment/marketplace mutation; no HashMap overwrite, ignored
  UUID or scaling of an old tier quote by a new quantity remains in this adoption path.
- The unquoted storefront quantity operation/DTO and their actual callers/old stock helpers are
  retired. Buyer quantity changes always use selected Pricing/Product plus explicit Inventory
  owner reads. Stock uses checked same-SKU replacement demand; money uses target-line quantity.
  Current Product/fulfillment identity must agree with the retained snapshot; no stored-price,
  Product-global-stock, first-SKU or unavailable-capability fallback is introduced.
- REST, GraphQL and native use one Commerce workflow. Native uses guarded reads/writes and actual
  caller principal/claims/correlation/locale; it does not authorize sanitized guest metadata.
  Native owner errors use one static inspect-before-retry message with bounded typed diagnostics;
  endpoint/input/cart DTO shapes are unchanged. The obsolete native price/error mappers are gone.
- Both Marketplace Cart snapshot mutations now acquire the same Cart row lock before
  reading/inserting/rebinding snapshots; a parallel writer cannot split Cart line money from its
  marketplace projection while a priced adoption is in flight. Read-only snapshot reads stay reads.
- FBA operation sets/source descriptors and guards follow the seven surviving storefront
  operations. Existing statuses/evidence are not upgraded to runtime proof.

New regression sources: **14 Rust functions** and **12 MJS functions** (9 Cart guard and 3 shared public-surface cases), all **unrun**. They cover
state/quantity/money/fulfillment drift, bad/duplicate/foreign/batch inputs, both factory paths,
quoted tier discount adoption with manual adjustments preserved, removal purpose isolation and
oversized-cart cleanup, aggregate replacement demand/overflow and source guard mutations.
The maintainer runs tests; Cargo/rustc, SQL/locking/concurrency, mounted/native/browser and
remote/provider execution remain unverified. No historical migration or stored state is rewritten.

### Executed scoped source evidence

- Scalar rust-fmt 0.3.0 and Tree-sitter parse/format the **29 changed Rust files** with idempotent
  formatting. This cannot establish type/name/lifetime/feature resolution or compilation.
- **29 scoped read-only source entrypoints exit 0** (the earlier Product/Pricing/HTTP guards plus the new
  priced-write/native/Cart-owner checks). Nine additional shared port-surface consumer gates also
  pass: **38 unique entrypoints overall**. No test runner or FBA policy-model simulation is run.
- Source inventory: **6219 Rust files, 27 targeted method/helper calls and
  26 request/update constructors**, including constructors hidden inside `vec!` token trees;
  zero targeted arity/required-field errors. All retired executable unquoted quantity references
  are absent. Same-named UI free functions are explicitly not treated as CartService calls.
- Node syntax checks cover **14 changed MJS files**, including unexecuted regression companions.
  Prettier 3.7.4 checks **15 MJS/JSON files**; four large existing guards retain their original
  layout to avoid unrelated style churn. No test companion is imported/executed by source guards.
- **102/102 local file-link targets in 14 changed documents** resolve. General anchors are not
  validated; the new dated Cart/Commerce/API headings are checked explicitly. `git diff --check`
  passes; branch/base and tracked historical migrations remain unchanged.
- All **14 new Rust / 12 new MJS regression functions remain unrun**. Rust/Cargo, generated schema,
  native/browser/remote providers, SQL/locking/contention/restart and runtime behavior are not
  certified. Existing tax/shipping recalculation remains in Cart's transaction; only the new
  Product/Pricing/Inventory observation path is asserted to precede locking.

### Formal blockers (reported, not bypassed)

- `python scripts/architecture_dependency_guard.py` cannot obtain metadata: Cargo is absent.
  No Rust build/clippy/feature check is presented as passed.
- The family FBA gate initially rejected Inventory's valid inline public facade because it
  required the exact `pub mod ports;` spelling. The existing canonical `requirePortSurface`
  now accepts inline or referenced public modules while still requiring every declared root
  port export, and the family gate reuses it. The family gate and all ten direct helper consumers
  pass in source-only mode; no Inventory implementation was reopened and no runtime status is
  promoted. Three added helper-regression sources remain unrun.
- The scoped remediation gate was attempted with `--crate rustok-cart --files ...` and rejected
  `include!("cart.rs")` / `include!("helpers.rs")` **source-marker strings in an existing MJS guard**
  in the cumulative branch diff. Both markers are present in the pre-task backup; this slice
  introduced no Rust `include!`. The policy was not disabled/changed to claim a pass. The gate
  remains blocked; architecture/Cargo checks would still require a Rust-capable environment.

### Remaining owner gates

- No monotonic whole-Cart revision, durable Cart command receipt, exact replay or automatic
  retry/key rotation is supplied by this fence. Existing per-dispatch native keys do not certify
  replay. A failed response after commit remains an unknown-outcome/recovery concern.
- The 2026-10-31 continuation above closes the context/repricing split at the Cart transaction.
  Pricing/stock are still observations, not reservations or a distributed transaction; selected
  remote execution and live authorization revocation fences still need retained evidence.
- CartService does not publish Cart-mutation outbox/receipt effects here. Downstream Order,
  Fulfillment, stock release/return and event/Index convergence remain Product step-8 work.


## Current state

Tax recalculation consumes `RegionTaxPolicyProjection` through the host-selected
`CartRegionTaxPolicyRuntime` in the active Cart transaction. Region
owns the mappings and channel-provider selection. The owner query reads base
policy and country rules in one statement. Cart and Commerce fixtures use
Region migrations and commands. The
[Region storage decision](../../../../DECISIONS/2026-11-04-region-storage-and-cart-tax-policy.md)
records this native boundary and its verification requirements.

`rustok-cart` owns cart state, line items, pricing and tax snapshots, cart
lifecycle, and the persisted storefront context. Its storefront package owns
cart inspection and safe decrement/remove mutations. `rustok-commerce` keeps
cross-domain checkout, channel, and deliverability orchestration; it must not
recover cart presentation or a duplicate cart service.

Native storefront server functions use `HostRuntimeContext` and the shared
transactional event bus. The owner package keeps GraphQL as the selected
fallback path and returns full shipping-option summaries. Inspection is a guarded read, not a
repricing write; decrement uses the canonical quoted quantity workflow and explicit removal uses
its target-only owner fence. Delivery grouping uses canonical
`shipping_profile_slug + seller_id`; legacy `seller_scope` is not a fallback
identity.

The Axum guest-cart capability adapter is owner-owned in
`rustok_cart::guest_access_http`; hosts compose it around REST/GraphQL and native
server-function requests without reimplementing token parsing, cookie emission,
or task-local scope. Native storefront server functions must validate the same
request-scoped guest capability before operating on a guest cart.

The canonical `CartStatus` remains the only cart lifecycle type. Atomic checkout
admission, existing-lock adoption, pricing resolution, and transition-race
recovery use `CartResponse::lifecycle_status()` or `CartStatus::parse`; unknown
persisted values fail closed. Mounted commerce finalization and compensation use
the same owner type for complete/release/replay decisions. Persisted and
transport `status` fields remain strings for backward compatibility.

## Native Region policy verification (2026-11-05)

This scoped continuation started from local `main` at
`f465936127921b0f57b2165afead3456c409a7ff`. It does not certify the full Cart
runtime, remote providers, or client parity.

- `cargo test -p rustok-cart --locked --offline --lib --test cart_service_test`
  passed 38 crate tests and 56 integration tests. These cover country-specific
  rates and inclusion, channel-provider precedence/normalization, discounted
  taxable amounts, foreign/missing Region refusal, and storage-failure rollback
  preserving the previous Cart line and tax snapshot.
- The added `tax::cart_without_region_recalculates_without_region_schema` test
  passed with the same integration target and `-- --exact`. It reverses the
  shipped Region migration chain in its isolated SQLite fixture and verifies
  committed Cart totals and line persistence without that schema.
- The Cart storefront source-boundary verifier and architecture dependency guard
  passed. The full Region reference lint remains open in the
  [Region owner plan](../../rustok-region/docs/implementation-plan.md#remaining-reference-gates).
- The scoped remediation gate passed with `--crate rustok-cart --files <changed paths>`,
  including `cargo clippy --package rustok-cart --all-targets -- -D warnings`.
- Commerce's focused `context_service_test` target passed all five tests after
  correcting its obsolete missing-Region assertion to the owner port's
  `region.not_found` code and adding the same refusal for a foreign Region.
- `cargo test -p rustok-commerce --locked --offline --test pricing_service_test --no-run`
  could not certify the older Pricing fixture consumers. That target imports
  private Pricing entities and has three Product constructors missing `brands`.
  It must migrate to the current owner contracts before its Region fixtures can
  be executed. Region and Cart tests do not establish that target's validity.

Workspace suites, long E2E, mounted client parity, and remote providers were not
run. The Commerce context target compiled with existing unrelated unused and
deprecated Brand API warnings; it does not establish a clean Commerce lint run.

## Accepted fulfillment-requirement cutover

**Implemented on 2026-09-25:** Cart persists the Product-owned digital/physical requirement in its immutable line
snapshot.
Cart shipping economics now read ShippingOption owner projections through an injected
typed port; Cart no longer queries Fulfillment entities directly, and a digital-only
recalculation short-circuits before any shipping-owner call. Delivery groups, shipping selections, and shipping totals cover physical
lines only. Digital-only carts have none of those records; mixed carts keep digital
lines outside every delivery group. Provider absence may reject a physical checkout
operation but must not make digital cart reads or checkout unavailable. The canonical
matrix is in
[`docs/architecture/settings.md`](../../../../docs/architecture/settings.md).

**2026-12-23 public-contract follow-up:** the normal Cart Cargo graph consumes
`rustok-fulfillment-ports`, not the Fulfillment runtime. The host selects both
shipping-option reader views together and publishes `CartShippingRuntime`; the
storefront, marketplace, promotion, atomic checkout and journaled recovery paths
reuse the same storefront reader. Standalone Cart without a selected reader
fails closed only when an option is required. Foreign tenant/option projections,
negative amounts, inactive options and mismatched currency cannot commit a Cart
write. A stalled reader is bounded by one two-second budget across selected
options. The owner remains responsible for the shipping catalogue; Cart does not
query its tables or instantiate its runtime. At that point Region and Tax remained
native runtime dependencies; the follow-up below removes Region.

Verification: all 106 Cart library and integration tests passed, including the
stalled-provider deadline and transaction rollback. Both server host tests
passed: an external reader is retained without local owner tables, and an absent
Fulfillment owner cannot be revived by a stale preconfigured reader. The normal/build Cargo tree
and FBA inventory confirm removal of the Fulfillment runtime edge (global direct
runtime imports: 67 → 66). The local graph index was stale for modified Cart
symbols; cross-module call sites, dependency edges and the changed source were
reviewed directly rather than treating the incomplete graph as clean evidence.
The server commerce feature and five SSR libraries (Commerce Admin, Cart, Order,
Payment and Fulfillment storefront) compiled. Four modified Commerce integration
test targets (`checkout_service_test`, `fulfillment_read_port_failure_contract`,
`graphql_runtime_parity_test`, `payment_service_test`) compiled; their complete
runtime suites were not executed. Cart and affected checkout source guards passed;
the remediation gate passed, including Cart all-targets Clippy with warnings denied.
The broader Commerce-domain smoke still reports unrelated Inventory invocation
trace drift, and the admin checkout-operation error-context guard has the same
19 baseline violations as the preceding commit.

**2026-12-23 Region public-contract follow-up:** `rustok-region-ports` now owns
Region read and tax-policy projection DTOs and portable read ports. Cart retains
its write snapshot by selecting `CartRegionTaxPolicyRuntime` at host composition.
The owner adapter borrows the existing transaction, never opens another, and
returns a typed tenant/region/channel projection validated before tax calculation.
The selected adapter is retained through guarded Cart, promotion, marketplace,
checkout and recovery services. Native buyer region lookup also uses the selected
portable Region read port rather than constructing a Region service.
Unscoped Cart never asks for Region; missing, invalid or stalled providers refuse
regional mutation and roll it back. The only remaining normal owner-runtime edge
in Cart is Tax.

Verification: 109 Cart and 21 Region tests passed (130 total), including Region's
real PostgreSQL 18.7 owner/read snapshot test. The Cart regression observes an
uncommitted line through its selected reader, without Region tables; absent,
foreign or stalled projections fail closed with transaction rollback. The
normal/build Cargo trees exclude Region/Fulfillment runtimes from Cart, and the
Region ports tree excludes SeaORM/SQLx and its owner. FBA inventory reports 65
runtime imports and 51 ports imports; Region passes strict layout lint (16/25
checked packages, excluding Automation/Workflow). Cart's only strict layout
blocker is Tax. The server commerce library and five SSR libraries compiled.
Both actual server host tests passed: a selected transaction reader works without
Region tables, and an absent owner cannot be revived by a stale configured reader
(132 tests total). Strict all-targets Clippy passed for Cart, Region and Region ports.
Three affected Commerce integration test targets (`checkout_service_test`,
`fulfillment_read_port_failure_contract`, `graphql_runtime_parity_test`) compiled;
the complete Commerce runtime suites were not executed. The existing unrelated
Inventory invocation-trace and Admin checkout-operation source guard failures
remain outside this slice. The affected Cart and Region source guards pass.
The local CodeGraph index was stale for changed symbols, so call sites and
impact were reviewed via source/dependency inspection rather than claiming
complete graph coverage.

**2026-12-23 Tax public-contract follow-up:** `rustok-tax-ports` publishes the
existing calculation DTOs and port plus shared request admission and provider result validation.
Cart no longer imports the Tax runtime in normal/build graphs. The host selects
a Tax reader for the existing Cart dependency bundle and all storefront,
marketplace, promotion, atomic checkout and recovery paths reuse that exact
selection. Native embedded Commerce compatibility explicitly composes the
owner's canonical adapter at its composition helper; mounted hosts never
construct a fallback. Tax calculations are bounded to two seconds and the
request is checked for currency, policy rates, country rule uniqueness and
nonnegative taxable amounts before invoking the provider. The result is checked
for target/currency identity, exemption, line/total agreement,
canonical currency precision and payable bounds before the transaction can
commit. A missing provider fails closed for regional Cart, while unscoped Cart
remains independent. Cart now has zero normal owner-runtime imports and passes
strict FBA layout lint. Tax also passes strict FBA layout lint. The global
inventory remains at 65 runtime edges because the explicit embedded Commerce
composition adds the native Tax edge removed from the Cart owner; portable
imports increase to 53. Eighteen of 26 inspected ports packages pass strict FBA
layout (Automation/Workflow excluded). This is native composition and portable
contract evidence, not a claim of standalone remote provider deployment.

Verification: all 114 Cart tests and 17 Tax owner tests passed, plus both actual
server host tests (133 total). The host retains the explicitly selected Tax port
and does not revive a stale provider when Tax is absent. The Cart regressions
cover missing provider, mismatched totals/targets/currency, negative amounts,
precision, exempt customers, invalid input admission and bounded wait, retaining
prior line and tax snapshots on failure. The portable Tax normal/build tree has
no SeaORM/SQLx or owner runtime; the entire Cart normal/build tree contains no
registered owner package except Cart itself. Strict all-targets Clippy and the
affected Cart/Tax source guards passed. The Commerce server feature and five
SSR libraries (Commerce Admin, Cart, Order, Payment and Fulfillment storefront)
compiled on the final source. Three Commerce integration test targets
compiled (`checkout_service_test`, `fulfillment_read_port_failure_contract`,
`graphql_runtime_parity_test`); complete Commerce runtime suites were not run.
The unrelated existing Inventory invocation-trace and Admin checkout-operation
guard failures remain outside this slice. CodeGraph was stale for modified
symbols, so the complete call sites and dependency impact were reviewed directly.

## FFA/FBA boundary

- FFA status: `phase_b_ready`
- FBA status: `boundary_ready` — the in-process cart checkout provider is
  exercised by compiled commerce checkout consumer tests for both successful
  completion and inventory-preflight release paths. Remote/fallback,
  context-update, and recovery execution remain open.
- Structural shape: `core_transport_ui`
- FBA provider contract: `CartCheckoutPort` / `cart.checkout`, covering the
  checkout snapshot plus context update and checkout lifecycle writes.
  in `crates/modules/rustok-cart/contracts/cart-fba-registry.json`.
- Static and no-compile runtime evidence:
  `crates/modules/rustok-cart/contracts/evidence/cart-contract-test-static-matrix.json`
  and `crates/modules/rustok-cart/contracts/evidence/cart-runtime-contract-smoke.json`.
- `scripts/verify/verify-cart-storefront-boundary.mjs` locks the storefront
  core/transport/UI split, native host runtime, GraphQL fallback, and removal
  of the legacy API layer.
- `scripts/verify/verify-ecommerce-typed-lifecycle-statuses.mjs` locks the
  canonical cart type plus atomic checkout, mounted finalization, and mounted
  compensation source cutover.
- Storefront repricing calls the pricing-owned `PricingReadPort` with a
  variant-first request and full resolved-price projection; it no longer calls
  `PricingService::resolve_variant_price` directly.
- Storefront native client error safety: `source_ready_unvalidated` — fetch,
  decrement, and remove preserve validation messages while technical native
  failures are remapped before `UiTransportError` aggregation to one static
  public envelope with correlation-aware, shape-only private diagnostics.
- The compiled commerce checkout channel-inventory regression executes the
  in-process cart checkout provider before product and inventory preflight.
  It is bounded provider-consumer evidence; lifecycle recovery and fallback
  execution remain open.
- Compiled provider-consumer evidence:
  `basic::complete_checkout_builds_order_payment_and_fulfillment_flow` proves
  snapshot/begin/complete lifecycle execution, while
  `validation::complete_checkout_rejects_line_item_without_channel_visible_inventory`
  proves snapshot/begin/release execution. Both run from
  `checkout_service_test` against the in-process provider.
- Storefront payment-collection reads use the owner-managed
  `CartCheckoutPort` factory rather than constructing `CartService` directly.
- Storefront REST and GraphQL cart reads and mutations consume
  `CartStorefrontPort`; the port preserves tenant, actor, channel, locale,
  deadline, and write-idempotency context at the owner boundary.
- Admin cart-promotion preview and application consume `CartPromotionPort`.
  Promotion target validation, tenant parsing, policy rejection, and owner
  mapping retain correlation plus context/request/error shape only. Tenant UUID
  rejection records a boolean parse-failure fact rather than the parser cause,
  while policy and owner events use a closed seven-value error-kind label rather
  than debug formatting. Raw tenant, actor, channel, cart/line-item identities,
  source, amount, metadata, lifecycle, tax, validation, database, parser-cause,
  and complete error values are not written by the guarded boundary. Status:
  `source_ready_unvalidated`.
- No new compile, lifecycle, restart, contention, or remote evidence is claimed
  by the typed source cutover or promotion diagnostic hardening.

## Checkout lifecycle source checklist

- [x] Keep one canonical `CartStatus` in the cart owner.
- [x] Use typed status admission in atomic checkout prepare and lock adoption.
- [x] Fail closed when a cart projection contains an unknown lifecycle value.
- [x] Use typed cart/payment/order lifecycle views in mounted checkout
  finalization.
- [x] Use typed cart and owner compensation snapshot views in mounted checkout
  compensation.
- [x] Guard processed paths against raw cart lifecycle matching.
- [ ] Execute atomic checkout, finalization, release, duplicate request,
  process-exit, restart, and unknown-status evidence.
- [ ] Prove remote/fallback lifecycle parity before any FBA promotion.

## Open results

1. **Keep cart-owned UI within the cart boundary.** Do not add quantity
   increase, add-to-cart, or checkout controls to the package until their
   cross-domain validation and orchestration contract is explicitly owned and
   composed.
   **Depends on:** commerce-owned checkout and validation contracts.
   **Done when:** any new surface consumes an owner-owned public contract with
   no cart business logic or presentation duplicated in the umbrella.

2. **Prove checkout provider fallback and recovery behavior against a live adapter.**
   Turn the locked in-process/remote case matrix into provider execution and
   fallback evidence before considering FBA promotion.
   **Depends on:** a commerce consumer and remote-adapter test environment.
   **Done when:** deadline, typed-error, degraded-mode, and snapshot parity are
   proven for the published `cart.checkout` contract, including write
   idempotency, context update, lifecycle recovery, and degraded behavior.

3. **Prove cart ports through live provider-consumer execution.**
   Commerce production adapters use `CartCheckoutPort`, `CartStorefrontPort`,
   and `CartPromotionPort`; static evidence confirms no direct
   `CartService` construction outside owner-side composition and locks safe
   promotion diagnostics without claiming execution.
   **Depends on:** compiled or live provider-consumer execution.
   **Done when:** transport execution covers checkout, storefront writes,
   promotion preview/application and failure mapping, fallback, recovery, and
   unknown lifecycle behavior.

4. **Document operational changes with checkout changes.** Add diagnostics only
   where runtime pressure identifies a concrete cart or snapshot failure mode,
   and update module and commerce documentation in the same change.
   **Depends on:** observed runtime signals or a changed checkout contract.
   **Done when:** the runbook, metrics, and recovery guidance match the actual
   owner and orchestration boundaries.

## Verification

- `npm run verify:cart:storefront-boundary`
- `node scripts/verify/verify-cart-promotion-port-error-safety.mjs`
- `node scripts/verify/verify-ecommerce-typed-lifecycle-statuses.mjs`
- `npm run verify:ecommerce:fba`
- `cargo xtask module validate cart`
- `cargo xtask module test cart`
- Targeted cart lifecycle, atomic checkout, finalization, compensation,
  repricing, shipping-selection, promotion, and checkout-preflight tests.

No verification command was executed in this source wave.

## Change rules

1. Keep cart persistence and storefront presentation in this module.
2. Update local docs, `rustok-module.toml`, and the umbrella commerce plan with
   a cross-module checkout contract change.
3. Update this status block and `docs/modules/registry.md` only with proven
   FFA/FBA boundary changes.

## Product buyer continuation (2026-10-30)

Buyer continuation: source-only checks; no tests or compilation.

Commerce now owns the Product-to-Cart workflow through selected Product/Pricing reads and the
guarded Cart port. Buyer command DTOs carry stable SKU UUID, positive-i32 quantity, ordinary price
context and exact expected locale, never displayed money or arbitrary price-list authority.
Authorization and immutable context are rechecked under the Cart write lock before distinct-line
insertion. This fulfills the source ownership prerequisite for the new buyer control, not the
remaining checkout/remote-provider execution gates above.

`use_buyer_cart` projects actor-bound visible state and retains known create IDs under their
original opaque tenant/token scope. JSON checkpoints are bounded and reject unknown fields.
Pending warnings precede IO and survive reload; failed persistence refuses writes. Initial URL
adoption is explicit; later actor changes restore their own hints. Next also marks generic Cart
mutations before IO and clears only its own matching marker. Neither implementation infers
principal continuity from token rotation. These are local recovery hints, not durable receipts,
multi-tab locks, exactly-once execution, rollback or proof that an unknown operation was cancelled.

Native Cart GET is now a guarded owner read, matching GraphQL: it does not reprice or mutate Cart
on restore/inspection. Only a successful missing result may clear a valid reference; inactive or
failed references remain refused. Sanitized guest metadata is not re-authorized as a guest secret.
Decrement uses the canonical quoted quantity workflow; explicit removal does not fetch replacement prices.

A common native contract declares endpoints once; SSR-only handlers and mapping are separate.
All five native and GraphQL operations (read, decrement, remove, create, add) use final public-safe
error mapping and bounded diagnostic facts. No raw technical string becomes a public error.

Rust, database/concurrency, guest capability/cookie continuity, mounted auth/tenant transitions,
WASM and remote-port verification remain unproven. New source regressions were added, not run.


## Selected Cart Tenant locale and transaction response (2027-01-01)

Historical checkpoint: superseded by the selected Channel transaction cutover
below; do not reconstruct the previous Tenant-based admission.

CodeGraph traced `cart_fallback_locale` to ordinary add, marketplace add,
and Cart response projection. Cart now uses its existing shipping/Region/
Tax composition binding to select `rustok-tenant-ports` locale transaction
authority as another independent optional slot. Host selection is shared
with Order and Flex, with explicit withdrawal taking precedence; no
consumer reads Tenant storage or falls back to a reconstructed default.
The namespace locale reader remains only in Channel, pending its own cut.

The exact contextual cart locale (or the selected Tenant default) is
admitted on the existing caller transaction via `read_for_authoring_on`
before Cart row locks and new authoring, exercising the same parent fence
as Order. A canonical enabled locale and valid scope/default/fallback are
required. Creation, context updates, checkout preparation, ordinary and
marketplace line creation use this selected evidence. Existing locale
snapshots are not rewritten when a language is disabled; historical title
reads and locale-independent embedded settlement keep their distinctions.

A single selected policy provides both authoring locale and default
display fallback, and the response is computed on the original transaction
before commit. All Cart mutations returning a `CartResponse` now materialize
that response before commit, with awaited rollback for a failed projection.
This removes the prior post-commit locale-provider error ambiguity, without
introducing a new receipt or replay scheme. Marketplace title, immutable
listing snapshot and readback remain one transaction. Context-free reads
now use a read snapshot and fail closed on missing or malformed selected
authority. Cart identity reads and external checkout settlement that do
not return titles do not acquire a locale dependency.

Test-only native fixtures explicitly select a configured language provider,
including when asserting Tax or Shipping withdrawal; no production fallback
is introduced. Locked metadata adds exactly Cart → Tenant, not a new
package, migration or owner-runtime dependency.


Verification at local HEAD `d001e1c8ff` plus worktree: **109 distinct Rust
cases passed, zero ignored** (32 Cart unit, 2 checkout concurrency, 1
lifecycle serialization, 70 Cart service, 2 Cart module and 2 Tenant
ports). The real SQLite selected native fixture adds ordinary and
marketplace titles in the newly configured script/region language, disables
that language, refuses new ordinary and marketplace writes without changing
the retained titles/snapshot, and proves rollback of a status change when
readback authority is withheld. The existing shipping, tax, repricing and
context/lifecycle tests still pass. Strict Cart and Tenant FBA layouts,
multilingual, priced-write and GraphQL cart-read source guards, and locked
metadata table pass: 71 owners / 48 nested ports / 104 portable pairs /
4 DDL-only Flex root pairs.
The locked `mod-commerce,mod-flex` production server and Cart storefront
SSR library typechecks passed, together with Cart shipping/Region/Tax
provider, Commerce Customer/Fulfillment provider, module-surface,
checkout, GraphQL parity, Fulfillment failure and both migration smoke
fixtures. These integration targets were compiled, not executed. The
previously invalid `None::<Read>()` expression in the existing Fulfillment
withdrawal fixture was corrected to the enum value; its withdrawal
assertion was preserved. No live PostgreSQL/deployed-profile evidence.

## Channel-selected Cart language and pricing identity (2027-01-01)

Cart now consumes only `rustok-channel-ports` for channel-scoped locale
admission, replacing its Tenant ports package edge. Independent authoring
uses canonical runtime syntax and the neutral presentation seed where absent,
and its required active storage scope remains a separate platform fence.
New channel Carts persist their selected effective locale before any pricing
observation; an ID-only Channel selector stays ID-only rather than gaining a
synthetic slug. Existing localized operations acquire the namespace and selected
Channel proofs before Cart row locks and recheck the observed Channel identity
under the lock. Unlike fresh writes, historical checkout/abandonment display
does not acquire a new publication grant. Both normal and marketplace writes
use the same admission; selected provider withdrawal or disabled language
refuses fresh effects. The response is still built before commit.

The atomic checkout price plan now binds the effective normalized locale
alongside currency, region and Channel. Cart rechecks it under its checkout
CAS transaction; mismatched evidence rolls back before applying line prices.
The Commerce prepared-order planner reads the saved Cart language rather than
renegotiating it with Tenant or current Channel publication. The general
Commerce storefront context (pre-quote request resolution / language options)
still requires migration to the selected Channel before the whole transport
cutover is complete; no plan or owner can use a guessed default after pricing.
See the [canonical migration sequence](../../../../docs/research/fluid-backend-architecture-unified-plan.md#channel-language-ownership-cutover).

Verification: 118 distinct Cart/portable and 403 Commerce library/module
tests passed (521 total), including native SQLite exact Channel default,
disabled language, immutable checkout title and substituted price-locale
rollback. Fifty source regression cases and strict Cart FBA/locked table
passed. Locked server Commerce/Flex + Cart SSR and affected integration
fixtures compiled; live PostgreSQL and deployed acceptance not claimed.
The locked normal/build Cart tree contains Channel ports, neither Tenant
ports nor Tenant/Channel owner runtime. Current FBA count 71/48/104/4.
