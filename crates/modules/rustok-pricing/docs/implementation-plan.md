# Implementation Plan for `rustok-pricing`

## Selected native Pricing command guarantees (2026-12-24)

Four published write operations share the existing tenant-scoped owner receipt
store and the exact Pricing transaction. Receipt admission precedes live
authorization of Product references; completed historical responses replay
without reviving an unavailable provider or a deleted Price List. A new
unadmitted Product command remains refused. A known rollback releases a
retryable receipt; failed rollback, deadline or uncertain commit cannot overwrite
the lease. Request fingerprint binds actor and request payload, including
context/locale relevant to the saved projection.

An optional expected price state (absent or exact amount/compare-at) and expected
Price List policy state are compared within the existing SKU/list locks. All four
commands preserve unconditional compatibility when no precondition is supplied;
this is state CAS, not monotonic revision or ABA protection. GraphQL now accepts
an optional caller `idempotencyKey`; the previous deterministic aggregate key
would conflict with later legitimate writes. Legacy GraphQL and native Admin
calls generate fresh invocation keys, and keyless uncertain GraphQL outcomes do
not advertise automatic retry. No FFA UI behavior, generated frontend client or
remote Pricing write server is being introduced.

Rule/scope mutation emits a typed Price List policy fact only on actual change,
updates operational timestamp, and preserves the separate localized-copy
revision. List scope verifies all child SKU tenants through the selected
nonlocking Product reference in bounded batches, retaining list -> nonlocking
proof order rather than taking an inverse SKU lock. The current Index base-price
projection excludes list rows; no synthetic SKU PriceUpdated or base revision
event is emitted. Contextual quotes re-read the active owner policy. The sealed
policy facts are durable invalidation inputs for a future contextual cache, not
evidence that a cache or remote consumer exists. Unmounted Price List lifecycle
CRUD, including status/window/delete event completeness, stays separate.

Source guard, 18 source mutation checks, generated sealed event digest,
Product lifecycle collaboration and locked contract table are verified.
The exact shipped base-price revision trigger was executed on disposable
PostgreSQL 16.13: list scope/rule updates retain revision 1, a base amount
update advances to 2, and base no-op/rollback preserve revision 2. This is
trigger evidence, not a fully mounted PostgreSQL Pricing command test.
Existing broad source failures (retired Channel diagnostic string, Inventory
trace drift, storefront media markers) reproduce identically against
`ad32108e03`. Executed 377 scoped Rust tests: 95 Events unit + 17 canonical event
contracts, 99 Pricing owner, three portable ports, 105 Commerce Pricing
integration tests, 31 Pricing GraphQL parity and 27 Commerce Pricing unit
tests. Actual SQLite Outbox-backed tests prove replay despite absent Product
authority, payload and stale-state conflict, actor-bearing contextual policy
events, known rollback and immediate same-key retry, legacy foreign SKU
refusal, GraphQL keyless distinct commands and explicit-key replay. Full
PostgreSQL command concurrency/replay and native UI/browser execution remain
unverified; the PostgreSQL evidence above is the real shipped trigger.
Locked offline default server/SSR check passed (13m53s), including
Pricing Admin native adapter compilation. Pure base and gRPC-client Pricing
ports graphs exclude owner runtime/Core/ORM. The strict owner lint still
identifies the existing service-only Channel runtime import, not a normal
server write-port dependency. No native UI execution or remote write claim.

## Pricing Admin full selected capability cutover (2026-12-24)

- The remaining administrative catalog list is a ninth portable
  `PricingReadPort` operation with a bounded page, status, locale and search.
  The canonical owner still selects Product and validates the Product projection;
  the native UI checks selected response page and exact item identities before
  mapping. Existing mounted query/context adapters retain their diagnostics.
- All four native Pricing Admin write operations now consume the authoritative
  selected `PricingWritePort` (variant price upsert, discount, list rule and
  scope). They preserve authenticated tenant/actor/request and explicit scope,
  with a fresh identity per admitted invocation and a bounded wait. A missing
  optional write binding cannot revive either a bare override or a native
  owner. No UI-local database query, EventBus or Product owner bindings remain.
  Price List rule admission uses the existing owner lock/window check and
  response projection **inside the write transaction**, replacing the duplicated
  native precheck SQL and out-of-transaction projection read.
- Price List response identity and command scope/value are checked before
  display/success. Public errors use the safe Pricing error policy, not private
  owner text. A timed-out command may have committed: no automatic retry or
  durable replay claim at that historical stage. The current selected native
  command section above now supplies receipt/CAS and operational list
  policy facts; client key retention, unmounted lifecycle and remote delivery
  remain separate.
- Existing `PriceListOwnerPort` create/update/delete and their DTOs now have
  one portable declaration in Pricing ports with identity-preserving owner
  re-exports; its existing native owner and localized Translation journal
  stay in the runtime. No mounted production lifecycle CRUD consumer was
  identified, so no speculative host registration or UI route is added.
- Pricing Admin SSR normal/build tree has no Pricing or Product owner runtime;
  pure Pricing ports normal/build excludes owner runtime, core and ORM. The
  domain-owner inventory counts remain 61 public / 59 runtime in the reviewed
  slice. One locked offline grouped run passed **174** Rust tests: 99 Pricing,
  4 Price List lifecycle port integration, 56 Pricing Admin SSR, 2 portable
  Pricing ports and 13 Product Relations (one existing disposable PostgreSQL
  Relations case ignored). The selected writer probe exercised all four commands
  with no local DB or Product runtime, including trusted actor/scope, distinct
  command identities, missing optional binding with a bare override, foreign
  tenant refusal and sanitized failures. Selected catalog list passed and
  explicit absence was refused. Existing Admin write scenarios passed under
  the same owner, with raw error-text expectations replaced by stable public
  codes and existing no-mutation assertions preserved.
- Seven affected source guards, 33 source mutation tests, docs governance and
  architecture table/staged gate passed. Final locked offline default server
  library/native SSR compilation passed (3m 48s), including Pricing Admin,
  Commerce and affected storefront profiles. No PostgreSQL, remote service or
  browser execution claim.

## Portable Pricing read/write declarations and selected native readers (2026-12-23)

- Eight read and four write operations, quote/projection/command DTOs, price
  provenance, and the safe public error presentation move into the existing
  `rustok-pricing-ports` package. The owner re-exports identical declarations,
  and keeps the canonical money/currency checks and all write/transaction and
  policy implementation. No new transport or replay receipt is claimed.
- Commerce mounted REST/GraphQL and server composition import the pure types
  directly; detached native composition remains in Commerce. Cart Storefront,
  Product Storefront and Pricing Storefront no longer import Pricing runtime
  directly. Product Relations replaces its final foreign-owner runtime dependency
  with the public Pricing quote port. Its one-unit comparison context uses
  canonical platform money normalization and preserves the exact owner response
  correlation. Base and gRPC-client normal/build Cargo trees of Pricing ports
  exclude Pricing/Product owner runtime, rustok-core, SeaORM and SQLx.
- CodeGraph located native preview, Product inspection and active-list factory
  calls outside composition. Pricing Admin now takes the same selected Pricing reader for discount preview,
  active price lists, Product detail and contextual batch quote; absent optional
  binding cannot revive a local owner from Product proofs. It verifies the
  returned Product identity and exact returned SKU cohort and quote scope before
  showing money. The original tenant/actor/channel request context and
  rejection policy are retained. Same-owner Admin writes, administration list
  and Price List lifecycle remain runtime-root and are a separate follow-up.
- Locked offline grouped unit verification: **168 tests passed** (99 Pricing,
  54 Pricing Admin SSR, 2 pure Pricing ports, 13 Product Relations). The
  existing disposable PostgreSQL Relations snapshot scenario remains ignored.
  The first compile exposed the Relations call to the previously runtime-root
  scope normalizer; its comparison scope now uses the canonical platform money
  utility. The first Admin run passed all owner reads/writes except three
  assertions for the old lowercase error message. They now assert the safe
  public static copy and `PRICING_REQUEST_INVALID` code (plus absence of
  internal validation data); the full grouped rerun passed.
- Six affected source guards and all 30 source mutation tests pass; the older
  query-pricing guard now sees the split declaration/factory sources and selected
  resolver, but still flags existing textual query inclusion drift. The
  locked FBA table and staged remediation gate pass. The reviewed graph is
  61 public / 59 runtime owner pairs (68 owners, 27 ports packages), with
  unchanged strict layout status. Final locked offline default server/native SSR check passed (3m 58s),
  including Pricing Admin, Pricing/Product/Cart Storefront and Commerce. No
  PostgreSQL, browser or independent provider execution claim.


## Product runtime dependency cutover — 2026-12-23

On merged main `2b974b6403`, Pricing stores the narrow
`ProductPricingReadBindings<T, D, E>` from Product ports: selected catalog
and identity readers plus the optional native SKU reference and revision
participants. The Product runtime projects its existing selection through
a compatibility conversion; Pricing's constructor and read/write facades
accept the portable carrier directly, without first constructing an embedded
Product. The standalone read service constructs the carrier from the existing
gRPC client. Product identity request/response validation and its eight
existing tests now live in the public package, not the runtime.

Ordinary catalog projections and replay consume public types. Discount preview
requires an explicit tenant and selected nonlocking SKU/parent proof in the
same snapshot as Pricing rows, Channel identity and price-list scope; it no
longer derives a tenant from Product storage. The named search quote receives
the selected native Product reference participant from Distribution, validates
the complete unique exact tenant/SKU correlation, and retains the borrowed
snapshot. Region proof and price/quantity calculations are unchanged.

For the embedded Index baseline, Distribution supplies the trusted static
Product-owned live-variant projection to the Pricing owner. The existing
single statement retains the Product/Channel share-lock NOWAIT fence, exact
tenant, parent, SKU and channel checks and version-one insert-on-conflict
semantics. It is not an arbitrary user SQL parameter, portable SQL contract
or remote transaction claim. The Product projection remains owner-owned.
The native PostgreSQL regression for this fence and the named snapshot
requires an isolated database; execution is not inferred from compilation.

The legacy implicit PricingService constructor is retired: production
composition and embedded dev fixtures explicitly choose a Product owner.
`rustok-product` is now a dev dependency only. Both server and service
normal/build graphs contain Product ports, not Product runtime.
The package requirement on Product remains because the capability is required,
and native Product ownership/migrations remain at composition. In the
reviewed FBA inventory the graph now has 68 owners, 26 packages, 54 public
and 63 runtime import pairs, with 19/26 strict layouts passing. Merged main
added SEO → Cache and Security → Cache; this slice removed one runtime
edge. Full declarations count 70 owners, 27 ports, 55 public and 64 runtime
pairs, not a deployment recipe; Automation/Workflow are excluded from the
reviewed slice. The remaining Pricing strict blocker is its service-only
Channel runtime. No new transport or cross-database write claim.

Final local verification after the cutover and merge `8285174345`: 497
scoped owner tests (99 Pricing, 334 Product and 64 Product ports; two
preexisting Product cases ignored), 10 Pricing public runtime, 100 Commerce
Pricing, 123 Commerce Catalog, 31 Pricing GraphQL and 51 Pricing Admin
SSR tests passed (812 executed Rust cases in total; unrelated GraphQL
cases filtered out). The eight moved identity-validation cases are counted
once. The selected external fixture executes without Product runtime
construction or Product tables, and refuses an external write. Native
tenant-mismatched preview refuses without exposing a price. Five stale
transport assertions were aligned to the existing safe owner/GraphQL error
copy and rerun; Admin preview explicitly checks that private cause text is
not returned. Strict Clippy passed after removing an unnecessary test clone.

The Commerce server and all four affected SSR libraries compiled, Commerce,
Distribution and Pricing Admin test targets type-checked (including the
native PostgreSQL named-quote and Index baseline targets), and the standalone
Pricing service and separate-process storefront test target compiled. The
ecommerce-schema smoke target compiled with the explicit checkout schema and
Commerce/owner server features. No PostgreSQL execution: the isolated database URL was not configured. FBA
table guard and five inventory tests passed; selected Product/Pricing source
guard 17/17, Product runtime-composition guard 7/7 and current public
error-safety v2 guard 78/78. The older historical
`verify-pricing-owner-port-error-safety.mjs` still refers to removed monolithic
source paths; the current v2 verifier checks the split source. This is not
installed-host or separate-process runtime acceptance.

## Selected Product SKU commands and catalog-price revision — 2026-12-23

The direct Pricing command path now selects the existing public
`ProductVariantPricingReferencePort` to lock and prove the exact tenant,
SKU and parent. `ProductCatalogPriceRevisionPort` and its typed
`ProductCatalogPriceRevision` request in the storage-free Product ports
package let the selected Product owner advance the catalog/SKU revision and
record its Index refresh cause in the borrowed Pricing transaction.
No direct Product runtime imports remain in Pricing commands or scope.
Mounted write composition constructs the service with the chosen runtime
directly; absence of either native participant fails before a write.
Ordinary native SKU price reads validate the selected nonlocking reference
and read Pricing rows in one repeatable snapshot. External read capability
alone does not authorize a native write.

Batch admission remains complete before publishing any event, and only the
last unscoped `PriceUpdated` envelope becomes the cause of a single Product
revision advance. Contextual price events do not advance the catalog
revision. The real SQLite owner/Outbox regression observes the exact
uncommitted envelope in the selected Product participant; a forced refusal
after the revision write rolls back single and batch prices, counters and
durable outbox. The canonical in-process write facade uses the same chosen
participant. Missing and foreign Product references refuse even when local
Product rows exist. All 99 Commerce Pricing integration cases passed, along
with 123 Commerce Catalog, 98 Pricing, 342 Product and 56 Product ports library
cases: 718 executed Rust tests (two preexisting Product cases ignored).
Strict Clippy for the changed owner/ports crates passed. The Commerce server
and four affected SSR libraries compile. The current source-contract guard
now follows the selected host PricingReadPort in checkout preparation,
durable checkout, native payment and shipping instead of expecting an old
local constructor. All 17 source-guard cases pass, including negative
mutations; the five inventory/guard tests also pass.

The separate PostgreSQL fixture exercises the real cause/target ledger
and a trigger refusal during the final ledger insertion. It type-checks with
the Commerce, Distribution and Pricing Admin test targets; execution requires
an isolated database, not configured in this run. SQLite does not implement
that PostgreSQL ledger. The existing standalone Pricing service and its
separate-process storefront test target also compile, not execute. The Product ports base and gRPC-client normal/build graphs exclude
ORM, core and owner runtime. Strict FBA remains 19/26 within the current
reviewed slice (54 public and 62 root import pairs); the full declared
inventory still includes 70 owners, 27 ports, 55 public and 63 root pairs.
Automation/Workflow are counted only, not reviewed in this slice.
At that cutover Product runtime still remained for ordinary catalog reads,
replay, named search snapshot and the live-SKU Index projection; the newer
runtime dependency cutover above closes those paths. Service-only Channel
runtime remains. No standalone remote write, generated-client or installed-host
acceptance is claimed by these native tests.

## Portable Product pricing lifecycle and selected structural reference — 2026-12-23

The reverse catalog collaboration now implements the generic `ProductPricingPort`
in `rustok-product-ports`; storage and platform errors remain typed through
host-selected handles. Product maps collaboration failures back to its existing
domain errors at its owner boundary. Initial price creation, replacement, cleanup
and public/catalog price projections retain the caller transaction and event writer.
The selected Product reference owner proves exact tenant/parent/SKU identity and
locks the SKU before Pricing effects; missing, malformed or foreign proof fails
closed. Legacy catalog/detail and storefront summary reads now carry explicit
tenant/parent scope, and pool reads use a short snapshot rather than substituting
for a borrowed transaction. Native host, detached compatibility and fixtures select
the authority explicitly. Mounted host selection keeps a supplied Product
reference capability and refuses an absent Product registration or an external
Product profile without a native participant. The Pricing reverse adapter has no Product runtime
imports. At that cutover, forward PricingService, catalog revision and Index
paths still had Product runtime references; the newer forward command slice
above resolves the revision participant but not the remaining read/Index edge.

Verification so far: 98 Pricing, 342 Product and 56 Product ports library tests passed
(two preexisting Product cases ignored), plus 123 Commerce Catalog and 96 Commerce
Pricing integration cases. The real embedded fixture checks Product parent proof,
price create/replace/delete and validated PriceUpdated outbox events in the same
transaction, then rolls everything back. A selected fake authority can read Pricing
without Product tables, while missing/malformed proof refuses reads and deletes.
The legacy nullable Variant fixture now separately tests refusal of a weight with
nine fractional digits and accepts the existing NUMERIC(20,6) limit; production
validation was not weakened. Product ports base and gRPC-client trees exclude
owner runtime/ORM. The table guard and five inventory tests passed. A fresh in-scope strict layout
run remains 19/26: Pricing is blocked first by Channel runtime and Product by
Flex. This validates layout independently of completed operations. No remote
transaction claim. Strict Clippy for Product ports, Product and Pricing passed.
The Commerce server and four SSR profiles compile. Commerce, Distribution and
Pricing Admin test targets type-checked; the existing service binary and its
separate-process test and PostgreSQL zero-migration smoke target compile without
executing external deployment or PostgreSQL. Cargo
normal/build graphs checked separately: both Pricing server and service retain
Product runtime, and only the legacy service retains direct Channel runtime.

## Selected Region currency authority — 2026-12-23

Pricing consumes `rustok-region-ports` in its normal/build graph. The Region
runtime is retained only as a dev fixture. The selected `RegionReadPort` checks
ordinary quote scope and currency before Pricing rows; a missing capability,
foreign/mismatched projection or currency mismatch refuses scoped quotes.
Host composition passes the selected reader through Commerce REST, GraphQL,
SSR, Cart and Product storefront. Detached schema compatibility roots explicitly
select the native owner. The named Product Search composition selects a
`RegionCurrencyTransactionRead<T>` for regional quotes within its admitted
borrowed snapshot; without a Region participant the scoped quote fails, and
non-regional quotes require no Region read. The native callback cannot commit
or replace the host's transaction. No remote transaction claim is made.

The strict Pricing layout remains blocked by Product runtime and the legacy
service-only Channel path. Fresh full in-scope layout: 19/26 passes; the
Pricing normal and service normal/build graphs have no Region runtime. The
Region ports package remains storage-free. 96 Pricing library and 11 Region
integration cases passed (one pre-existing PostgreSQL test is ignored).
The server Commerce profile and all four affected SSR profiles compiled;
Commerce/Distribution unit and integration targets type-checked. Both owner
packages passed strict Clippy (`--lib --tests -- -D warnings`), and the existing
standalone Pricing service profile compiled. The Region
registry verifier and GraphQL Cart pricing context guard passed, including
five inventory/table tests. The older Product/Pricing source guard retains
five already-present checkout/native-payment marker failures and one stale
durable-checkout mutation fixture, confirmed against unchanged `07db5ff445`;
12 of 14 targeted source-guard cases now pass. No new marker failure was
introduced at that time. The later forward SKU command slice reconciled these
stale source markers with the already-selected host PricingReadPort and added
negative mutation coverage: all 17 current source-contract tests pass.
The embedded host composition does not cache generated Pricing
readers across new host selections, preserving explicitly registered external
Pricing providers. The focused server unit regression passed: composing a fresh host with a different
Region reader creates a new Pricing adapter while an explicitly supplied Pricing
provider remains authoritative. Total 108 executed Rust tests.

The subsequent reverse Product lifecycle and forward SKU/price-revision
cutovers above resolve the concrete `ProductPricingPort` coupling and use
explicit native transaction participants. The Product live-SKU PostgreSQL
projection must stay owner-owned and selected by composition. Ordinary
catalog/replay reads and the standalone Product wrapper also remain
separate runtime dependencies.

## Standalone Channel selection cutover — 2026-12-24

CodeGraph and the actual storefront card-price chain
(`load_storefront_base_price_input` → `resolve_storefront_channel` →
`canonical_channel_scope`) require only `ActiveChannelSelectionPort`. The
read-only process now explicitly selects the Channel-owned
[`rustok-channel-embedded`](../../rustok-channel/embedded/README.md) reader.
The native Channel factory and legacy ChannelService trait implementation use
the same implementation, preserving tenant, activity, service grant, selector
pair and deadline checks. The PostgreSQL adapter uses the existing
Channel-owned active-selector relation, including the schema-shadow guard.
The process no longer constructs either native transactional Channel reference
participant. Channel remains a dev fixture only in Pricing.

The public contract is unchanged, the adapter has no migration or write
authority, and the separately launched service still requires a co-located
migrated Channel database. This is not a remote Channel transport or independent
storage claim. Strict Pricing layout passes after disabling implicit binary
discovery (there is one explicit feature-gated service binary).

Verification: 208 scoped Rust tests executed successfully: 106 Channel owner
and 99 Pricing owner cases, two native active-reader cases (SQLite and real
PostgreSQL 16.13, including temporary shadow, second tenant, inactive identity,
ambiguous stored slug, and typed unavailable storage), and one standalone
Pricing gRPC process case against disposable PostgreSQL. The process refused
missing, inactive and foreign Channel slugs before contacting Product; an
active selection reached the selected Product endpoint, timed out and never
fabricated a locally priced result. Revoking the Channel then refused the next
request. The older positive two-owner process test compiles but needs the real
Product binary; it was not run here. Base and gRPC-client Channel port graphs
contain no SeaORM/SQLx, embedded adapter or owner runtime. Pricing server and
service normal/build graphs exclude the Channel, Product and Region roots;
only the service feature selects the native Channel adapter. Locked/offline
production-only standalone binary check passed (2m 10s), as did 53 source
mutation checks, architecture dependency/table, docs and remediation gates. The older structural-reference source assertion was updated to
the already migrated authoritative Bundles/Relations command bindings.
The two historical pricing read/write-local-context evidence scripts still
reference removed monolithic paths on the pre-change HEAD; reconcile their
diagnostic evidence and checks during final uniform source-layout convergence,
not by weakening the current runtime tests.


## Selected native Channel runtime — 2026-12-23

Native Pricing runtime constructors no longer instantiate Channel services. A
host-selected `PricingChannelRuntime` carries the existing portable
`ActiveChannelSelectionPort` plus co-located reference-read and write participants.
The Distribution factory binds the Channel owner only at composition. Commerce
REST/GraphQL and native admin/storefront paths propagate the selected runtime;
detached legacy schemas explicitly compose the native owner. A missing provider
refuses scoped operations before persistence and never reselects a local owner.
Unscoped prices require no Channel lookup. The caller’s read snapshot, identity
checks, write locks and commit/rollback behavior are unchanged.

At that checkpoint the default `server` dependency graph directly imported only
`rustok-channel-ports`, not `rustok-channel`. The separately launched service
still retained the Channel root; the later standalone selection cutover above
removes that dependency. Product and Region runtime boundaries were migrated in
subsequent passes; legacy embedded Channel port features and independent service
topology remain separate migration work. No remote replacement is
introduced in this slice. The final focused verification passed 206 tests:
95 Pricing owner cases, 14 Pricing port cases, one selected server composition
case and all 96 Commerce pricing cases. Native Pricing Admin/Storefront, Cart
Storefront and Product Storefront SSR and the existing Pricing service feature
compiled. Old Commerce fixtures now explicitly bind Pricing/Inventory/Taxonomy
owner capabilities. Batch price writes preflight every stored monetary
predecessor and validate all successors before sending any event; a corrupted
later row cannot emit a partial batch event or advance the catalog revision.
The existing canonical Channel pair and effective discount of final rounded
money are tested without changing the pricing calculation.

## Product downstream owner continuation (2026-10-30; source only)

Selected Channel pair correlation now delegates to
`ChannelReadPort::read_selected_channel`; Pricing still owns trusted-context admission and
all price math. Global fallback source rows do not erase the exact request context.
Commerce adds quote/parent/quantity/context checks without a second resolver. New Channel
and Commerce regression sources are unrun.

Selected Product identity composition is implemented in source. The existing
`ProductCatalogReadRuntime` carries an optional `ProductVariantIdentityReadPort`; embedded
construction registers the same CatalogService and external construction requires explicit
capability supply. Pricing captures the full selected runtime. No capability, failed owner
read, wrong tenant/parent/SKU, omission, duplicate or reordering activates a local Product
fallback or converts an identity refusal into an unpriced item. Exact proof precedes Channel,
Region and tenant-less price-row IO. Inspection pages use that same selected catalog and
bounded identity capability; metadata projections validate tenant/root/SKU shape before rows.

Both canonical and module-path read/write factories require `(db, event_bus, product_runtime, channel_runtime)`
and enter the admitted wrappers. Commerce REST/GraphQL, Cart/native buyer, native Pricing and
Order/Payment/Fulfillment preparation preserve that selection. Durable staged completion takes
`*_with_product_runtime`, not a bare catalog Arc that loses capabilities; its Pricing resolver
captures the same runtime as its plan builder. All eight canonical reads retain the caller's
positive, at-most-30-second wait budget. Standalone metadata SDK projections also retain that
budget and full caller context. Timeout does not prove SQL/network cancellation.

The remaining direct native Cart decrement constructor is also migrated: canonical Pricing
factory, selected Product runtime, actual actor/claims/correlation, saved Cart locale and saved
channel pair only. Missing/mismatched request context and malformed saved quantity/channel
refuse before repricing; a page/default selector never fills a missing Cart selector. This is
selection/context correction, not proof of quantity CAS, aggregate tier policy or convergence.
Public inspection reuses the same stored-money validator as quotes and rejects malformed
currency/precision rather than advertise an invalid sale; existing row bounds stay enforced.
Stable-link correlation preserves Product's requested/fallback/any-locale lookup behavior.

Native admin preview now uses the context-aware port with the actual authenticated actor,
claims, tenant, locale, correlation and request channel. Exact tenant/SKU proof precedes price
preview IO; embedded apply helpers check tenant before preview too. A missing Price List is not
reported as a missing Product. Owner retryability is retained, including permanent unsupported
capabilities; public messages remain static. Root embedded SDK construction is an explicit
baseline, not request-time fallback after selected-capability failure.

SKU price authoring still locks local Product Variant state. External Product profiles therefore
refuse SKU upsert/discount/legacy preview with
`pricing.product_write_capability_unavailable` (Unavailable, non-retryable) rather than pretend
that read identity is a distributed write protocol. Missing selected read capability reports
`pricing.product_identity_capability_unavailable`. Remote writes, receipts/CAS, list invalidation
and remote Inventory are not implemented or certified by this slice. No second money engine,
provider-selection registry, persisted identity or historical rewrite is introduced.

Focused regression sources cover an external selected owner with **no Product tables**, valid
unpriced items, exact metadata, malformed/foreign/reordered replies, deadlines, pages, stable
links, Price List refusal and explicit unsupported writes. They are **unrun**. Static check
commands/results are recorded in the [Commerce plan](../../rustok-commerce/docs/implementation-plan.md)
and [verification guide](../../../../docs/verification/README.md#product-downstream-sku-contracts).
No Rust compilation, tests, database, mounted or real remote-provider execution is claimed.

### Targeted consumer review (2026-10-30; source fixes, not runtime proof)

Source inspection found two compilation defects missed by the earlier formatter/arity scan:
Cart's optional locale reached a string constructor, and the actually mounted GraphQL repricer
called an aliased Pricing factory without its selected Product runtime argument. Both are
corrected. All eight migrated existing-line repricing/quantity-edit sites now share Commerce's
`read_storefront_cart_line_quote`: saved Cart channel replaces page context, locale inherits the
admitted caller only when absent from Cart, and the owner response is correlated before writes.
The staged resolver retains the real request context instead of constructing a synthetic service
caller and `en` locale. Permanent owner refusal metadata stays non-retryable in Checkout,
GraphQL and the mounted runtime SDK; a typed transient Cart-pricing boundary also remains
retryable at the final staged mapper. The subsequent [canonical HTTP continuation](../../rustok-commerce/docs/implementation-plan.md#canonical-http-retry-advice-2026-10-30)
adds optional exact advice to the shared REST envelope and known owner mappers; it does not
alter native/GraphQL wire contracts or certify quantity/tier/CAS/Inventory release gates.

Focused regression sources are unrun. The [Commerce review record](../../rustok-commerce/docs/implementation-plan.md#targeted-pricing-review-2026-10-30)
distinguishes current source checks from the original handoff and records remaining gates.

## Current state

`rustok-pricing` owns price resolution, price lists, pricing rules and scopes,
and its admin/storefront UI packages. The resolver already covers the active
price-list overlay, channel-aware context, typed percentage adjustments, and
the deterministic base-row precedence rules. Admin and storefront use
module-owned core/transport/Leptos layers; native server functions are host-neutral
and retain GraphQL as the parallel selected path.

`PricingReadPort` / `pricing.read_projection` is implemented by
`PricingService`. The contract registry and no-compile smoke lock deadline
policy, typed error mapping, and declared fallback profiles, but the FBA
provider has not yet been executed against live persistence or a remote
consumer path.

Canonical root read construction uses `InProcessPricingReadPort`. The wrapper
retains the delegated `PortContext`, typed identity and bounded request-shape facts,
and exact local outcome context around the `PricingService` port implementation.
The wrapper does not implement price selection; the quote continuation below evolves
that owner execution and its DTOs. Known identifying validation, not-found, and conflict envelopes are
returned with stable non-identifying messages while preserving kind, code, and
retryability. The module-path read factory forwards the same admitted root wrapper;
it is not a raw-service bypass.

Canonical root write construction now uses `InProcessPricingWritePort`. The wrapper
retains the delegated write/idempotency context and safe typed identity or bounded
shape facts for all four `PricingWritePort` operations. Known identifier-, handle-,
SKU-, quantity-, and owner-value-bearing messages are normalized while preserving
kind, code, and retryability. `PricingService`, the write trait and DTOs, GraphQL
mutations and saved projections retain one owner implementation; module-path construction
now forwards the canonical wrapper with the selected Product runtime. Existing event and
receipt limitations remain separate release work.

The port accepts variant-first resolution when a cart snapshot has no product
id and returns the full resolved-price projection required to persist pricing
adjustments; cart storefront repricing therefore no longer calls
`PricingService::resolve_variant_price` directly.
The durable checkout pricing resolver also calls `PricingReadPort` with typed
tenant, admitted caller (or explicit service delegation), locale, channel, correlation, and deadline context.
REST, GraphQL, and native storefront cart repricing, plus REST and GraphQL
add-to-cart line-item resolution, use the same projection port instead of
resolving variants through `PricingService` directly. The commerce GraphQL
admin/storefront pricing roots now resolve the complete bounded SKU set through
the batch projection port while preserving an absent-price result as `null`.
The storefront active-price-list GraphQL root now uses a typed list projection
operation with context-derived locale and channel scope.
The admin product-pricing GraphQL root also uses a typed owner projection with
an authenticated actor, locale, channel, correlation, and deadline context.
The storefront product-pricing-by-handle GraphQL root uses the matching public
projection operation and retains its channel-visibility input.
The GraphQL discount preview uses the typed read port with an authenticated actor.
`PricingWritePort` owns the GraphQL admin mutations for variant-price upsert,
percentage-discount application, active price-list percentage rules, and price-list
channel scope. The write provider checks deadline/idempotency-key admission before it
invoked the pricing owner service (at that historical stage without durable receipts/CAS), returned the saved owner projection, and preserves
the effective locale plus fallback locale for rule updates. This is static boundary
evidence only; no live provider-consumer transport execution has been recorded.

Pricing storefront GraphQL public errors are source-hardened at the selected transport
facade: captured network, HTTP, unauthorized, GraphQL-rejection, and unknown displays
are mapped to static public messages with a per-call correlation id and bounded request
shape diagnostics. Pricing admin GraphQL public errors now use the same owner policy for
bootstrap, active-price-list, product-list, and product-detail reads. Request validation,
The original diagnostic slice did not change GraphQL/native execution. The quote
continuation below deliberately evolves read DTOs, documents and owner calls; native
mutation durability remains open. Source/type checks do not promote runtime or mounted status.

## Authoritative quote continuation (2026-10-29)

The current work first corrects the Pricing owner contract before Product's
axis-aware storefront consumes it. See the
[split ADR continuation](../../../../DECISIONS/2026-03-25-commerce-module-split-product-pricing-inventory.md#pricing-resolution-continuation-2026-10-29).

Implementation boundary:

- Product-owned bounded SKU identity read; no full-product-per-variant validation;
- shared single/batch resolver with normalized context, one Pricing snapshot and
  timestamp, explicit unpriced SKUs and source provenance;
- Channel-owned identity completion and contradictory/foreign context refusals;
- strict stored-rule/price validation, equal-priority conflict refusal, currency
  precision and non-stacking sale semantics that cannot raise a current sale;
- canonical native/GraphQL effective-price consumers use the same batch port;
- public atlas counts/currency coverage come from `storefrontPricingCatalog`, not
  fabricated values or eight product-detail fetches; canonical URL encoding keeps
  selector values from changing query boundaries;
- no contextual-price fallback to raw catalog rows in Product/Pricing clients.

This block is source-only until the maintainer runs the scoped owner, persistence,
transport and UI checks. Tests are not executed by the agent at the user's request.
The subsequent Product block still owns real sparse-tuple storefront selection,
URL/accessibility/locale parity and downstream identity verification.

Outstanding Pricing extensions are deliberately not disguised as complete:
`PricingWritePort` currently validates idempotency-key presence but has no durable
command receipt or expected-price state/CAS protocol; list rule/scope changes need
complete typed invalidation/outbox semantics before price caching is introduced;
there is no installed-state ambiguity repair inventory, tax-inclusive quote policy,
customer-group eligibility or general promotion stacking engine. These require
owner commands/ADRs and concrete consumers, not UI-local arithmetic or fallback.

## FFA/FBA status

- FFA status: `in_progress` — the owner UI surfaces exist and must retain
  native/GraphQL parity and the core/transport/UI boundary.
- FBA status: `boundary_ready` — provider metadata and static contract evidence
  are ready, while runtime contract and fallback execution remain pending.
- Structural shape: `core_transport_ui`
- Canonical root providers: `InProcessPricingReadPort` and
  `InProcessPricingWritePort`; owner execution remains `PricingService` in
  `ports.rs`, and `rustok_pricing::ports` is a compatibility path.
- Evidence: `crates/modules/rustok-pricing/contracts/pricing-fba-registry.json`,
  `crates/modules/rustok-pricing/contracts/evidence/pricing-contract-test-static-matrix.json`,
  `crates/modules/rustok-pricing/contracts/evidence/pricing-runtime-contract-smoke.json`,
  `crates/modules/rustok-pricing/contracts/evidence/storefront-graphql-error-safety-source.json`,
  `crates/modules/rustok-pricing/contracts/evidence/admin-graphql-error-safety-source.json`,
  `crates/modules/rustok-pricing/docs/read-local-context.md`,
  `crates/modules/rustok-pricing/docs/write-local-context.md`,
  `crates/modules/rustok-pricing/docs/storefront-graphql-error-safety.md`,
  `crates/modules/rustok-pricing/docs/admin-graphql-error-safety.md`,
  `scripts/verify/verify-pricing-read-local-context.mjs`,
  `scripts/verify/verify-pricing-write-local-context.mjs`,
  `scripts/verify/verify-commerce-domain-fba-runtime-smoke.mjs`,
  `scripts/verify/verify-pricing-admin-graphql-error-safety.mjs`,
  `scripts/verify/verify-pricing-storefront-graphql-error-safety.mjs`,
  `scripts/verify/verify-pricing-admin-boundary.mjs`, and
  `scripts/verify/verify-pricing-storefront-boundary.mjs`.

## Open results

1. Execute `PricingReadPort` against live persistence for
   `resolve_product_price` and `read_price_list_projection`, including the
   declared embedded and GraphQL fallback profiles. The owner has a targeted
   SQLite integration test for the two successful read operations and
   missing-deadline rejection; the in-process provider test passed. Done when
   the observed calls also prove the consumer degraded modes rather than only
   static markers.
   Dependency: runnable commerce consumer composition for the declared
   fallback profiles. Verification: `npm run verify:ecommerce:fba` plus
   `cargo test -p rustok-pricing --test pricing_read_port_runtime`.
2. Complete the dedicated pricing transport handoff from the umbrella
   `rustok-commerce` facade. Done when the owner exposes its selected public
   transport contract directly and commerce composes it without re-exporting
   pricing services, DTOs, or entity aliases.
   Dependency: an approved atomic public-contract migration. Verification:
   `npm run verify:pricing:admin-boundary` and
   `npm run verify:pricing:storefront-boundary`.
3. Finish the remaining Pricing 2.0 rule semantics: tiers, adjustments, and
   deterministic rounding across active price-list rules. Done when resolution
   tests cover precedence and rounding for every supported context; multi-layer
   promotions orchestration remains owned by `rustok-commerce`.
   Dependency: the stable owner transport and product variant data. Verification:
   targeted pricing resolution and money-semantics tests.
4. Prove canonical pricing diagnostics and retire compatibility bypasses.
   **Status:** source-complete / unvalidated for root read/write construction and
   storefront/admin GraphQL public error envelopes. Execute invalid-context,
   invalid-actor, product/variant mismatch, missing price/list, duplicate identity,
   inventory conflict, storage, invariant, network, HTTP, unauthorized, and GraphQL
   rejection scenarios. Retain traces proving that raw handles, SKUs, UUID-bearing
   messages, tenant identifiers, locale/search/status values, quantities, currencies,
   prices, percentages, and GraphQL/HTTP cause text do not cross canonical public
   boundaries. Audit direct `rustok_pricing::ports` callers and either migrate or
   explicitly accept them. Shared `port.*` admission diagnostics, runtime evidence,
   browser evidence, and remote-profile parity remain open.

## Verification

- `npm run verify:pricing:admin-boundary`
- `npm run verify:pricing:storefront-boundary`
- `node scripts/verify/verify-pricing-admin-graphql-error-safety.mjs`
- `node scripts/verify/verify-pricing-storefront-graphql-error-safety.mjs`
- `node scripts/verify/verify-pricing-read-local-context.mjs`
- `node scripts/verify/verify-pricing-write-local-context.mjs`
- `npm run verify:ecommerce:fba`
- `cargo test -p rustok-pricing --test pricing_read_port_runtime`

## Boundaries

- Pricing owns resolution, price-list/rule lifecycle, and pricing UI policy.
- Product owns catalog and variant data; commerce owns orchestration and any
  multi-layer promotions workflow.
- Hosts only compose owner UI packages and pass effective locale, channel, and
  runtime context without creating package-local fallback chains.
- Keep raw handles, SKUs, tenant or resource identifiers, locale/search/status values,
  currency values, prices, percentages, GraphQL/HTTP cause text, and returned pricing
  rows out of owner diagnostics; retain only typed identity and bounded shape facts.


## Quote continuation verification and next boundary

Implemented source: Product identity batch/page port; Pricing single/batch/catalog
reads; typed resolution refusals; bounded deadline and row probes; source/context/time
DTOs; Commerce GraphQL and checkout metadata; native Pricing/Product consumers;
Next/Leptos Pricing read projections and selector links; checkout identity/quantity guards
and preserved definitive/transient error kinds; Product contextual-unpriced
refusal and explicit unavailable presentation. Focused Rust and JS regression sources
are added, not executed.

Scoped Next frontend API/core and expanded changed UI/host strict TypeScript checks
passed in the implementation workspace. The expanded check does not certify a full
application build or the earlier Next admin block. Rust source is parsed/formatted
with Scalar rustfmt WASM, not compiled. Final non-test source/format/document checks
are recorded with the handoff; no tests or runtime smoke suites are executed.

Next: finish Product's real sparse SKU axis selector in both storefronts, preserve
explicit SKU/quantity/context in URLs, distinguish unavailable/unpriced/not-requested
states throughout the buyer UI, refresh quotes after quantity/context changes, and
wire the cart handoff through the actual cart/context owner. The existing Product
storefront context sanitizers/default derivation and quantity controls are not a
certified implementation of that next boundary. A price-list preview must not be
presented as customer eligibility or a locked checkout price.

Maintainer checks (unrun by the agent):

```sh
cargo check -p rustok-pricing
cargo check -p rustok-product
cargo check -p rustok-commerce
cargo check -p rustok-pricing-admin --features ssr
cargo check -p rustok-pricing-storefront --features ssr
cargo check -p rustok-product-storefront --features ssr
cargo test -p rustok-pricing --test pricing_read_port_runtime
cargo test -p rustok-commerce --test pricing_service_test
cargo test -p rustok-commerce --test graphql_runtime_parity_test pricing
node --experimental-strip-types --test apps/next-frontend/packages/rustok-pricing/src/core.test.mjs
node --experimental-strip-types --test apps/next-frontend/packages/rustok-product/src/catalog/pricing.test.mjs
```

PostgreSQL/MySQL repeatable-read, concurrent list/rule/row changes, SQLite snapshot
behavior, read-timeout cancellation, mounted native/GraphQL and browser evidence are
still required. Installed-state remediation and historical migration safety were not
inferred from fixtures.


### Recorded non-test checks for this continuation

- Strict Next frontend API/core TypeScript check: passed, including unused-local/
  parameter checks. Expanded changed Pricing/Product UI + Product host page check:
  passed, zero TypeScript errors (not a full application build).
- Scalar `@scalar/rust-fmt` 0.3.0 WASM: 39 scoped Rust sources parsed/formatted with
  edition/style edition 2024. This is not `rustc`, Cargo, macro or SQL verification.
- Prettier: 15 scoped Next TS/TSX/MJS sources formatted. Fluent: four catalogs parsed,
  no duplicate keys, two EN/RU key-set pairs equal; pinned next-fluent type generation
  ran. GraphQL: 28 selected documents syntax-parsed, not executed/schema-certified.
- Source-only guards passed: Pricing read local context, native/GraphQL storefront
  error safety and aggregate storefront boundary, Commerce query pricing safety,
  Pricing public error policy, Product lifecycle collaboration, ecommerce FBA
  registries. The lifecycle guard was aligned with the existing claimed persisted-
  override reread; no recovery implementation was changed.
- Tests, Cargo/Rust compilation, Clippy, architecture checks requiring Cargo metadata,
  database/concurrency, runtime smoke suites and mounted/browser checks remain unrun.
  The earlier remediation gate is blocked by missing Cargo; it is not reported green.
- Historical migrations and persisted data are unchanged. No installed-state repair
  inventory or destructive retirement was attempted.


## Targeted recheck (2026-10-30)

This is a bounded review of the quote continuation and its actual consumers, not an
activated audit or completion of Product's remaining buyer flow. The Pricing math,
priority, snapshot and error paths were reread; this recheck does not certify them
without the maintainer's Rust/database execution.

Corrections made in source:

- Next selections, results, discovery and failures are scoped to tenant, auth, locale
  and executor identity. Scope changes derive a clean selection before the first IO,
  rather than fetching once with another scope's handle/channel/list/region.
- Failed re-quotes clear the quote, but retain only same-scope non-quote discovery
  controls. Lists/currency coverage also match the channel intent. Changing currency
  clears the old region, and coverage includes the explicitly selected Product even
  outside the first eight catalog items. Reset is an explicit clean-route action.
- Pricing/Product consumers reject mismatched quote/inspection mode, currency,
  quantity, missing quote context/time and effective-price currencies. These are
  transport-projection integrity checks, not another pricing or eligibility engine.
  Next uses the Pricing SDK guard; Rust storefront cores guard their own projections
  on both selected paths. A missing/foreign SKU is still not an unpriced quote.
- Next Pricing reads reject GraphQL errors even alongside partial data. An errored
  nullable product field cannot be interpreted as a successful not-found result.
- The shared Next Apollo client disables in-flight query deduplication: Apollo's
  query/variable key excludes tenant/auth headers. Keeping the endpoint-shared client
  must not combine different viewers' concurrent reads. This deliberately trades
  redundant same-viewer requests for scope isolation; no per-token client/cache registry
  or alternate transport was introduced.
- Canonical Pricing reads resolve an active ID, slug, or pair through
  `ActiveChannelSelectionPort`. Native storefront composition uses the Channel
  provider selected by the host and refuses a scoped read if none was supplied.
  The embedded baseline uses the same port. Transactional price writes retain
  the owner identity lock; this read contract cannot replace it.
- Native Pricing admin bootstrap reads channel options through the host-selected
  `ChannelAdminOptionsReadPort`, including inactive channels. The public selector
  remains active-only. Active price lists use the Pricing list projection port and
  trusted request context. Explicit ID-only/slug-only selectors do not borrow the
  host channel's other half; contradictory selectors and inconsistent tenants refuse.
- Product's identity-page row probe uses the actual requested Product count × 256 + 1,
  rather than reserving a full 48-Product probe for every smaller page.
- The actual Next `/pricing` RSC route no longer passes an ordinary executor function
  to a client component. A host-owned client wiring bridge imports the shared executor.
  Its server props are serializable and carry the original query even after an SSR read
  failure. Region context is retained, omitted quantity remains omitted for inspection,
  malformed quantities refuse instead of `parseInt`/default-one coercion, and invalid
  requests have an explicit localized reset view. The existing `currency` route key is
  retained to match Rust; no alternate query vocabulary was introduced.
- The single Next URL quantity parser now lives in the Pricing SDK; Product's host
  imports it there without a compatibility alias. The Rust Pricing route validates raw
  quantity in core/transport before either provider starts IO. Product's separate
  unfinished Rust buyer-route hardening is not claimed complete.

Regression sources added/extended (not executed): Next Pricing scope/discovery,
context, wire-response, partial-error, URL and RSC wiring cases; shared GraphQL
concurrent tenant/auth isolation and partial-error cases; Rust quote-projection
integrity, pre-provider URL quantity rejection and native admin channel-selector cases.

Recorded non-test verification for the final review source:

- Scoped strict Next API/core typecheck and expanded affected UI/host typecheck:
  zero errors, including the actual Pricing RSC route/client bridge. These use cached
  tooling with one canonical React declaration path, not a full application build.
- Scalar rustfmt WASM: 40 scoped Rust files parsed/formatted idempotently, not compiled.
  Prettier: 20 scoped TS/TSX/MJS files. Three MJS files syntax-checked, never executed.
- Ten source-only guards pass: the previous eight plus Pricing admin boundary and admin
  GraphQL error safety. Pinned Fluent type generation includes the new EN/RU messages.
- No tests, Cargo/Rust compilation, Clippy, database/concurrency, mounted/RSC runtime,
  hydration or browser checks were run. Cargo/rustc/psql are absent. Existing static
  evidence does not turn any runtime gate green. Historical migrations remain unchanged.

Additional maintainer commands (unrun):

```sh
cargo test -p rustok-pricing-admin --features ssr --lib
cargo test -p rustok-pricing-storefront --lib
cargo test -p rustok-product-storefront --lib
node --experimental-strip-types --test apps/next-frontend/src/shared/lib/graphql.test.mjs
```

Mounted Next `/pricing` should be checked for RSC serialization/hydration, malformed
and valid URLs, missing/failed initial data, tenant/auth/locale changes and failed
re-quote recovery. Native/GraphQL channel-selector parity and concurrent multi-tenant
Apollo execution still require the maintainer's runtime evidence. Product's real
axis selector, quantity refresh, URL/cart context handoff, Pricing write receipts/CAS
and list invalidation/outbox completeness remain pending as recorded above.

## Product buyer quote admission continuation (2026-10-30)

The previously pending sparse buyer selection/URL/quantity/context handoff now has source
implementations in both clients; see the Product plan. Shared quote admission requires explicit
nullable effective money, complete canonical context and valid RFC3339 observation time. Next
rejects prose/impossible calendar dates rather than trusting Date.parse normalization; Rust uses
the existing workspace Chrono parser. Public quote helpers are exported rather than duplicated in
Product or Cart. Quotes remain observations, not reservations, tax or list/customer eligibility.

This is not Pricing write CAS/receipts, list invalidation, downstream certification or mounted
buyer proof. Tests are intentionally unexecuted; Rust/toolchain and backend verification remain
maintainer gates.

## Cart quantity adoption continuation (2026-10-30; source only)

The [Cart-owned fence](../../rustok-cart/CRATE_API.md#priced-mutation-adoption-2026-10-30-source-continuation)
now binds quoted quantity/context/material inputs before adopting line money under the Cart lock.
Commerce shares one REST/GraphQL/native quantity workflow and checks aggregate **replacement**
stock demand separately from target-line tiers. Batch updates reject stale/duplicate/unknown
lines; no stored-price fallback remains for missing buyer SKU identity. This does not add a
Pricing write receipt, monotonic Cart revision or price hold. The [Commerce handoff](../../rustok-commerce/docs/implementation-plan.md#cart-quantity-adoption-2026-10-30)
retains unrun regression, downstream/outbox and runtime gates. The 2026-10-31 continuation below
supplies Cart-local context/pricing atomicity, without claiming remote or runtime execution.


## Cart target-context batch continuation (2026-10-31; source only)

Commerce now prepares complete target-context Cart prices with the existing selected Pricing batch
port, not a second engine. Groups retain expected Product parent plus per-line quantity before
Product identity proof and tenant-less money reads; variant deduplication/chunking stays within the
256 bound. Ordered response/parent/SKU/context/explicit-price correlation and one inherited operation
deadline precede Cart's single locked context/price adoption. Unsupported batch capability is not
recovered through single reads, local providers or old prices. No Pricing API/schema, price/stock
hold, write receipt or historical data rewrite is introduced. See the [Commerce handoff](../../rustok-commerce/docs/implementation-plan.md#atomic-cart-context-adoption-2026-10-31)
and [Cart contract](../../rustok-cart/CRATE_API.md#atomic-context-and-pricing-adoption-2026-10-31-source-continuation).
Regression sources remain unrun, compilation and remote/mounted/database execution unproven.
