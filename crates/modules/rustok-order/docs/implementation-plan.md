# Implementation plan for `rustok-order`

## Leptos Commerce native order-change consumer cut

The Commerce admin SSR transport now consumes its selected public Order
read and post-order command capabilities; Order native runtime remains
dev-only in that package. The same Commerce executor handles apply for
SSR, GraphQL and REST, including exchange refund scope, exact effect
fingerprint and receipt handling. The consumer uses the existing portable
Order change read/page proof before accepting a projection and shared
Commerce command response proof for exact change/tenant/order/type/state.
A withheld capability cannot revive a native Order provider. Browser
hydrate has no backend Order dependency; no new Order ports or owner
edge. Locked offline packet: 594 distinct Rust passes (42 actual admin
SSR/contract), two ignored, 106 source mutation cases; hydrate WASM and
production marketplace-financial server checks passed. See the [Commerce implementation record](../../rustok-commerce/docs/implementation-plan.md#leptos-order-change-selected-contract-and-executor-parity).

## Portable admin/post-order command carriers

On base `c94551431e`, both selected Order command runtimes now belong to
`rustok-order-ports`. They contain only an optional public trait object;
an unavailable binding refuses commands with typed PortError. The native
factory is only composed by the host or explicit test fixtures. HTTP,
mounted GraphQL and detached GraphQL select the same public binding;
explicit withdrawal beats stale bare/runtime data, and an independent
Order registry does not imply local storage. Direct post-order GraphQL
commands no longer require a database or event-bus handle. The ordinary
cancellation orchestrator admits only an explicitly selected Order
transaction participant before peer effects; the host may construct that
participant only when it selects its native Order command owner, not an
opaque external provider. No native fallback is inferred. No changes to
Order receipt, transaction, or write admission semantics.

The Commerce backend now declares Order native only as a dev fixture
dependency. Its locked normal/build tree excludes the Order root.
The FBA declaration table is 71 owners, 44 ports, 96 portable imports and
10 owner-root pairs. At that backend checkpoint, the separate Leptos SSR client still had
direct OrderService access; the subsequent consumer cut above replaces
it. This is not deployed-profile acceptance.
The first locked/offline scoped packet passed 616 distinct Rust cases:
397 Commerce unit, 53 selected transport (including mounted/detached
command withdrawal), 92 GraphQL parity, nine cancellation, two storefront
return, 21 native Order unit, 29 Order service and 13 portable tests;
four ignored. All 106 source mutation regressions, nine relevant source
guards, strict Order FBA lint and dependency/table checks passed.
Final Commerce repeat (553 cases) and production marketplace-financial
server library check passed after removing the stale request-local
event-bus condition on shipment projection and aligning HTTP read
selection. The orchestration wrapper is private; the targeted
withdrawn-admin/selected-transaction regression passed without mutating
the authorized Payment collection. Scoped remediation gate passed.
CodeGraph traced the original runtime and orchestration callers; the
post-edit targeted queries hit a stale index and the bounded sync timed
out during parsing. Final direct caller/import and locked dependency
inspection covered the changed boundary.
Server-host regression authored, not executed;
PostgreSQL/deployed profile acceptance remains separate.

## Direct GraphQL projection reads and shared response proofs

All six complete/post-order query operations now use the selected
portable OrderReadPort directly. The native adapter and Commerce share
exact tenant/resource, known lifecycle, nested scope, filters and bounded
unique page identity proof. The explicit unavailable reader is portable
and never constructs native Order. The resolver retains trusted actor,
channel, locale and deadline; typed NotFound alone produces a detail null.
No Order task-local, fake OrderService or raw OrderError bridge remains.
Native Order read factory composition belongs to the host; fixtures
select explicit native adapters. No new package or owner edge.
Locked offline packet: 605 distinct scoped Rust successes (396 Commerce
unit, 52 transport including the new mounted/detached selected/withheld
read regression, all 92 GraphQL parity, two storefront return GraphQL,
21 Order unit, 29 Order service integration and 13 portable); four
ignored. The new fixture's tenant module-policy admission was explicitly
bound and its targeted rerun passed. Owner and consumer both verify
response scope. 106 source mutation regressions, nine relevant source
guards and architecture/table checks passed. Locked production server
`commerce-marketplace-financial` library compilation passed. Host selection/
withdrawal regression authored; full server test/restart/deployment/remote
acceptance not run.


## Selected cancellation transaction and portable compensation participant

The defining native-transaction-generic cancellation and compensation
participant contracts and saved scope are now in Order ports. Native
query rows and error adapters are private to Order. Ordinary Commerce
cancellation uses a selected admission and transition authority; exact
response scope and cancelled state are shared public proofs. A concurrent
cancelled transition is adopted by the same owner without reapplying the
participant. Host absence or an opaque admin provider does not construct a
local cancellation service. Checkout compensation now has one native
owner factory selected by the host with Commerce's Inventory participant;
its existing unpaid lock, attempt fence, receipt/replay and rollback
semantics remain. No new package or owner edge.
Locked offline packet: 629 scoped Rust successes (396 Commerce unit,
51 selected transport, 92 GraphQL parity, 9 ordinary cancellation,
43 Inventory/Order reservation and adoption, 21 Order unit, five native
lifecycle/transaction cases and 12 portable), six ignored; zero failures.
New selected authority absence and foreign tenant/Order pre-effect refusal
cases passed. 100 source mutation regressions and active cancellation/
compensation boundary guard passed; strict FBA, table, architecture and
scoped remediation checks passed. Locked production server `mod-commerce`
library compilation passed. Real host selection/withdrawal fixture
authored; PostgreSQL and full server/deployed runtime tests remain separate.


## Selected paid-label admission and checkout identity binding

The portable paid subset reader exposes only requested current-paid
Order IDs under one tenant and the recovery-service actor; it keeps the
same native status query with strict bounded request and response
validation. The old root existence wrappers and unused paid instance
wrapper were retired after CodeGraph found no remaining callers. The
native paid helper is private to the owner. Commerce uses the selected
existing checkout identity reader for first exact journal binding and
immutable Order CAS on subsequent checkpoints. No additional package
or owner-import pair. Scoped Rust packet passed 609 tests, three ignored;
portable subset substitution and duplicate refusal and selected paid
worker sweep tested. 100 source mutation cases passed; locked production
server `mod-commerce` library check passed.


## Selected staged checkout Order lifecycle commands

Pending creation and confirmation now have one public defining
`CheckoutOrderLifecyclePort`. The `CheckoutOrderLifecycleBinding` binds
the actual CheckoutOrderIdentityPort to the writer authority; host
composition can select it or withhold it. The native adapter delegates
to the owner transaction that already binds Order and checkout identity;
it observes before create and reads actual persisted evidence after
success or ambiguous failure. The immutable request digest and response
proof are public, preserving the existing digest for valid staged
requests, excluding the derived hash itself. Confirmation proves the
persisted exact operation/Cart/Order relation and remains a separate
command after Inventory adoption. Native Order error mapping preserves
the earlier bounded consumer codes without exposing raw owner errors.


## Checkout projection read: single public contract, no recovery writer

The selected reader is defined in Order ports, native stored identity
proof stays with Order, and Commerce requires the exact returned
tenant/Order/lifecycle. The retained read adapter is read-only. The
previous unused dual-hash resume/confirm operation and public request
were removed after CodeGraph and source confirmed no callers; historical
writer evidence is not a serving contract. The regular creation,
confirmation and owner-local checkout identity paths remain. Locked offline packet:
606 scoped Rust successes, three ignored; native exact stored identity
read/refusal and mounted fresh/replay withdrawal covered. 91 source
regression cases passed.


## Select checkout payment settlement at Commerce composition

The existing portable Order commerce registration now has a settlement
slot. Duplicate registration conflicts, explicit withdrawal overrides
bare/registered authority, native factory stays in the server host.
Commerce checks exact selected response tenant/Order/payment and
paid lifecycle using the defining package validator; the native Order
implementation uses that same validator after its existing identity and
payment reference checks. The historical completed receipt read path
does not require a selected writer. Other native checkout operations are
still open. 602 scoped Rust successes, three ignored; selected response
substitution and withdrawal plus completed replay covered, including all
92 GraphQL parity tests.


## Publish checkout owner contracts for Commerce

On base `c94551431e`, identity read/bind, completion/read-result,
compensation and payment settlement use their single defining contract in
`rustok-order-ports/src/checkout.rs`. Existing native adapters implement
the identical traits; the owner-private identity-to-projection mapper
keeps persistence out of ports. Wire fields, immutable hashes,
authorization and lifecycle/transaction behavior remain unchanged.
Commerce imports these and existing Order read/admin/post-order DTOs
directly from the portable package. Strict FBA layout, portable
normal/build tree and declaration inventory checks passed. Native
creation/recovery and transactional cancellation still require further
selected capability migration. The locked offline packet passed 472 distinct
Rust cases (392 Commerce unit, 35 checkout, 8 cancellation, 21 Order unit,
7 Order checkout identity/completion cases, 9 portable), one ignored.
12 source regression cases passed; the known GraphQL Order parity
conflict was not rerun in this packet.


Last reviewed: 2026-07-31

## Current state

`rustok-order` owns order lifecycle, snapshots, adjustments, tax lines,
transactional outbox events, returns storage, and the module-owned admin and
storefront packages. The server composes owner-owned dashboard analytics only;
it does not query order events directly. `rustok-commerce` provides checkout
orchestration, not an order-service facade or duplicate order transport.

The post-order foundation includes returns and item validation plus a preview /
apply / cancel order-change skeleton. It deliberately does not perform payment
or fulfillment side effects. Checkout completion is owner-owned through
`CheckoutCompletionPort`; the public GraphQL and native storefront paths use
the same typed request/result contract and select transport via `execute_selected_transport`.

Order owns `order_checkout_identities`, an immutable typed projection that binds
a checkout operation to one order and, for live writes, one source cart plus
immutable snapshot/request hashes. `CheckoutOrderIdentityPort` publishes reads,
bind, and explicit legacy adoption over that owner state. `CheckoutCompletionPort`
now owns idempotent create/place/replay plus result reads by cart and operation.

Staged checkout invokes the completion command instead of constructing
`OrderService` or separate creation/confirmation executors. An explicit
order-owned in-process recovery adapter supplies the full order-line projection
needed for inventory adoption and accepts the previous staged hash format only
for upgraded/crash recovery. New order creation never uses that compatibility
adapter.

The recovery adapter and mounted commerce projection validation now use the
canonical `OrderStatusKind`. Pending legacy orders resume through the owner
confirm command. Confirmed, paid, shipped, and delivered outcomes are replay-safe;
cancelled and unknown lifecycle states fail closed. Persisted and transport
status fields remain strings for compatibility.

Checkout compensation invokes `CheckoutOrderCompensationPort`. Identity
resolution, legacy adoption, lifecycle reads, cancellation, replay adoption, and
safe error mapping remain inside `rustok-order`. Commerce receives only a typed
nullable compensation snapshot and no longer constructs `OrderService` on the
mounted compensation path.

The currently identified checkout compensation wrapper and owner
payload-diagnostic sites are source-closed / unvalidated. Public wrapper events
retain only stable `PortError` kind and message shape. Owner events retain only
static `OrderError` variant, aggregate text/UUID/opaque-payload shape, static
parse failure facts, and transition/reconciliation text shape. Public envelopes,
identity policy, cancellation, replay, and lifecycle routing are unchanged.

Captured checkout payment settlement invokes
`CheckoutOrderPaymentSettlementPort`. Order owner validates checkout, cart, order,
and payment-collection identity; transitions a confirmed order to paid; and adopts
paid, shipped, or delivered replay only when the payment reference and method
match. The mounted commerce fulfillment stage no longer constructs `OrderService`.

The currently identified checkout payment-settlement post-delegation mapper and
canonical owner payload-diagnostic sites are source-closed / unvalidated. Wrapper
events retain only stable `PortError` kind and message shape. Owner events retain
only static `OrderError` variant, aggregate text/UUID/opaque-payload shape, static
parse-failure facts, and a closed lifecycle status label. Public envelopes,
identity policy, settlement, replay, and payment-identity routing are unchanged.

The shared checkout write-admission and context-rejection diagnostics used by both
compensation and settlement are source-closed / unvalidated. Admission events
retain stable code, static `PortErrorKind`, message presence/length, retryability,
and safe context shape. Tenant, actor, and causation rejections retain only static
parse-failure, expected-operation presence/non-nil, and mismatch facts plus the same
bounded error shape. Complete `PortError`, message text, debug kind, and UUID parser
payloads are not retained. Admission severity and tenant/actor/causation ordering
are unchanged.

Legacy order metadata remains a temporary compatibility input only inside
order-owned adapters. Legacy rows retain `NULL` for unknown cart, payment,
shipping, or hash facts rather than fabricating attribution. The metadata bridge
and old JSON indexes must be removed after all completion/result consumers use
typed identity exclusively.

Complete order, return, and order-change projection reads are published through
`OrderReadPort`. `CommerceOrderReadRuntime` carries one host-selected owner port
through the default server, `HostRuntimeContext`, Commerce HTTP, and Commerce
GraphQL schema data. Mounted GraphQL, storefront HTTP, and admin REST complete-order
and post-order query consumers use the same port with authenticated actor, resolved
channel, effective locale context, deadline, public error policy, filters,
ordering, pagination total, locale fallback where applicable, and ownership
behavior preserved. Runtime evidence remains open and unvalidated. The superseded
admin post-order GET functions remain compiled but unmounted until maintainer
compile and mounted-parity validation permits their removal.

## Accepted fulfillment-requirement cutover

Order line snapshots must preserve whether fulfillment is required. Digital-only
orders are valid without fulfillment rows; physical fulfillment items must cover the
required quantity exactly; mixed orders expose only the physical subset to
Fulfillment. Missing Fulfillment may block physical execution but must not block
digital order creation or historical reads. The canonical matrix is in
[`docs/architecture/settings.md`](../../../../docs/architecture/settings.md).

## Flex attached values

- [x] Trace [Order's attached value commands](../src/services/order.rs) through
  the host (2026-12-24 CodeGraph callers, source and feature verification).
  The earlier read-only portable Flex schema/policy contracts did not cover
  `resolve_attached_payload`, exact-locale preparation, persistence or cleanup.
  Create, regular reads, and host-admin update/delete all reach the shared
  attached-value store. Order owns its schema definitions, row lock and
  reserved metadata; Flex owns the localized-value persistence. Several
  preparation/merge functions are pure shared field-schema logic, not
  additional cross-owner commands.
- [x] Publish the selected native Flex storage participant for the six admitted Order/Forum host-admin operations with storage-neutral scope/DTO/errors and explicit host wiring.
- [x] Bind the same selected read/transaction participant into ordinary Order service, public owner factories and mounted Commerce composition.
  Keep the Flex selection inside the Order owner at host composition. Commerce's
  remaining concrete Order calls are bound to the selected Order native runtime,
  without receiving a Flex dependency. Continue replacing remaining concrete
  Commerce → Order compatibility calls with the selected public owner contracts.
  Detached compatibility callers must explicitly select a native participant for localized use.
  Second CodeGraph pass: the [selected native Tenant locale policy](#selected-order-locale-policy-2027-01-01)
  replaces the six actual `display_locale_on` call sites rather than declaring
  Order fully migrated on layout alone.
  Move create preparation and localized persistence into the admitted donor
  transaction; keep metadata read resolution on one snapshot, including receipt
  replay. Do not introduce a local Flex
  service fallback or place SeaORM in the portable package.
- [x] Keep the Order lock, metadata and localized writes in one admitted
  transaction. Test update, clear, rollback after a failed localized write,
  preservation of unrelated metadata, locale fallback, tenant isolation and
  withdrawal. Check the consumer graph and rerun the [layout check](../../../../docs/research/fluid-backend-architecture-unified-plan.md#contract-package-layout-checks).
  Evidence: 57 successful Order Rust tests plus the donor transaction regression
  on isolated PostgreSQL 16.13; all 43 Commerce checkout/cancellation tests passed.
  The ordinary create/read/list path rejects missing authority and rolls back a
  substituted proof, including the attached-value rows; the selected provider
  resolves the committed localized payload. Order normal/build links no Flex owner.
  Strict layout passes; detached and remote compatibility remain separate.

## FFA/FBA boundary

- FFA status: `in_progress`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`
- Transport profile: GraphQL-only single-adapter; native/GraphQL admin parity is in progress.
- FBA provider contract: `order.checkout_completion` in
  `crates/modules/rustok-order/contracts/order-fba-registry.json`.
- Additional workflow contracts:
  - `order.checkout_compensation` in
    `crates/modules/rustok-order/contracts/order-checkout-compensation.json`.
  - `order.checkout_payment_settlement` in
    `crates/modules/rustok-order/contracts/order-checkout-payment-settlement.json`.
- Published provider ports: `CheckoutCompletionPort`,
  `CheckoutOrderIdentityPort`, `CheckoutOrderCompensationPort`, and
  `CheckoutOrderPaymentSettlementPort`.
- Source-ready internal projection boundary: `OrderReadPort`; it is not a new FBA
  provider contract.
- Order read source evidence:
  `crates/modules/rustok-order/contracts/evidence/order-read-port-source.json`.
- Static contract evidence:
  `crates/modules/rustok-order/contracts/evidence/order-contract-test-static-matrix.json`.
- `scripts/verify/verify-order-admin-boundary.mjs`,
  `scripts/verify/verify-order-storefront-boundary.mjs`,
  `scripts/verify/verify-order-read-port.mjs`,
  `scripts/verify/verify-commerce-graphql-order-read-port.mjs`,
  `scripts/verify/verify-commerce-storefront-order-read-cutover.mjs`,
  `scripts/verify/verify-commerce-storefront-post-order-read-cutover.mjs`,
  `scripts/verify/verify-commerce-admin-post-order-read-cutover.mjs`,
  `scripts/verify/verify-commerce-admin-order-route-error-context.mjs`,
  `scripts/verify/verify-commerce-storefront-transport-handoff.mjs`,
  `scripts/verify/verify-commerce-order-identity-boundary.mjs`,
  `scripts/verify/verify-commerce-checkout-completion-cutover.mjs`,
  `scripts/verify/verify-commerce-checkout-compensation-owner-boundary.mjs`,
  `scripts/verify/verify-commerce-checkout-owner-stage-boundary.mjs`, and
  `scripts/verify/verify-ecommerce-typed-lifecycle-statuses.mjs` lock the current
  UI, transport, projection, identity, staged-consumer, lifecycle, compensation,
  and payment settlement split.
- No status promotion is allowed from source inspection. Clean/upgraded
  migrations, compile/tests, contention, restart, and remote-profile evidence
  remain missing.

## Post-order command idempotency workstream

- [x] Persist owner-owned `order_command_receipts` with tenant/actor/key/command/request-hash identity and a constrained pending/completed state.
- [x] Admit create/apply/cancel order-change and create/complete/cancel return commands through the durable receipt before mutation and commit the receipt with the mutation.
- [x] Replay the exact stored response for the same caller identity and classify conflicting payloads as typed idempotency conflicts.
- [x] Fail closed on incomplete or corrupt receipts instead of executing the command again.
- [ ] Execute replay, conflict, crash/restart, contention, and clean/upgraded/down/reapply migration evidence on SQLite, PostgreSQL, and MySQL.
## Checkout identity, completion, compensation, and settlement workstream

- [x] Create owner-owned `order_checkout_identities` persistence without a
  foreign key to commerce-owned checkout tables.
- [x] Enforce one identity per checkout operation, order, and known source cart.
- [x] Enforce tenant/order consistency and monotonic identity enrichment on
  PostgreSQL, SQLite, and MySQL source paths.
- [x] Backfill valid operation and hash facts from legacy metadata without
  inventing an unknown source cart or missing hashes.
- [x] Publish typed reads by operation/cart plus idempotent bind and explicit
  legacy adoption through `CheckoutOrderIdentityPort`.
- [x] Keep legacy metadata lookup inside order-owned compatibility adapters;
  consumers receive typed snapshots/projections and safe `PortError` values.
- [x] Implement one idempotent `CheckoutCompletionPort` owner command for
  create/place/replay and result reads by cart/operation.
- [x] Retain payment collection and shipping-option facts as monotonic typed
  identity fields when those facts are available.
- [x] Cut staged checkout creation/confirmation over to
  `CheckoutCompletionPort` and owner-provided typed recovery projection.
- [x] Use `OrderStatusKind` in checkout recovery and mounted projection
  validation; unknown states fail closed without raw string policy matching.
- [x] Publish `CheckoutOrderCompensationPort` with operation/cart/order identity,
  owner-local legacy adoption, cancellation replay, and manual-reconciliation
  outcomes for orders with financial or fulfillment effects.
- [x] Cut mounted checkout compensation over to the order compensation port.
- [x] Close the currently identified checkout compensation wrapper and owner
  payload-diagnostic sites at source level without changing public envelopes,
  identity policy, cancellation, replay, or lifecycle behavior.
- [x] Publish `CheckoutOrderPaymentSettlementPort` with typed checkout/payment
  identity, owner-local settlement, replay adoption, and payment-reference
  conflict classification.
- [x] Cut mounted checkout fulfillment settlement over to the order payment port.
- [x] Close the currently identified checkout payment-settlement post-delegation
  mapper and canonical owner payload-diagnostic sites at source level without
  changing public envelopes, identity policy, settlement, replay, or payment
  identity behavior.
- [x] Close shared checkout write-admission and tenant/actor/causation rejection
  payload diagnostics at source level without changing admission severity,
  validation order, returned `PortError`, or owner delegation.
- [x] Remove direct `orders` SQL and direct `OrderService` construction from the
  staged order stage, mounted pipeline, compensation, and fulfillment settlement
  source.
- [x] Add focused SQLite source tests for journal reads/replay/contention,
  completion result reads/conflict, and owner-port legacy adoption.
- [x] Add static boundary verifiers for direct commerce order SQL, staged
  completion, typed recovery lifecycle, compensation, and payment/fulfillment
  owner-stage cutovers.
- [ ] Execute the full static verifier set against a repository checkout.
- [ ] Execute order/commerce compile and targeted Rust tests.
- [ ] Execute clean/upgraded/down/reapply migrations on SQLite, PostgreSQL, and
  MySQL and retain constraint/rollback evidence.
- [x] Serialize order lifecycle, order-change, and return status transitions with owner-row
  locks and serialize return-quantity admission on the parent order row.
- [ ] Execute PostgreSQL/MySQL concurrent completion/admission, compensation,
  payment settlement, kill-point, restart, and remote-adapter evidence.
- [x] Remove old JSON expression indexes, generated columns, metadata identity
  writes, old creation/confirmation/compensation/pipeline source, and
  `adopt_legacy` after every production consumer is cut over.

## Order projection read source checklist

- [x] Publish one owner `OrderReadPort` for complete order detail/list plus
  return and order-change detail/list projections.
- [x] Preserve `OrderResponse`, `OrderReturnResponse`, and `OrderChangeResponse`;
  page/per-page handling, owner totals, descending ordering, complete return items,
  and current status/customer/order/type filters.
- [x] Use `PortContext.locale` and explicit tenant-default fallback only for the
  currently localized complete-order projection requests; retain resolved request
  locale as context for non-localized post-order reads.
- [x] Require `PortCallPolicy::read()` and parse tenant identity from
  `PortContext` for all seven operations (including the saved inventory-binding batch).
- [x] Map every current `OrderError` variant to stable `PortError` policy without
  owner-message control flow.
- [x] Export the canonical `in_process_order_read_port` factory and all typed
  request/page contracts.
- [x] Retain source evidence and focused guards without claiming runtime parity.
- [x] Publish and host-compose `CommerceOrderReadRuntime` while preserving an
  externally installed runtime.
- [x] Require the host-selected runtime in Commerce HTTP and GraphQL schema-data
  composition.
- [x] Cut admin REST order list/detail over to the owner port while preserving
  locale, channel, deadline, filters, pagination total, detail aggregation, and
  public envelopes.
- [x] Cut GraphQL order list/detail over to the host-selected runtime through the
  mounted resolver scope while retaining an embedded-schema in-process fallback.
- [x] Propagate authenticated actor, request channel, and effective locale into
  GraphQL order read context; unauthenticated or embedded reads retain explicit
  service/no-channel and truthful unknown-locale fallback.
- [x] Cut storefront HTTP order detail and shared ownership reads over to the
  host-selected runtime while preserving customer resolution, locale fallback,
  public envelopes, and the concrete operations that follow ownership validation.
- [x] Cut storefront return and order-change list reads over to the host-selected
  runtime while preserving filters, ordering, complete DTOs, totals, and envelopes.
- [x] Cut GraphQL return/order-change detail and list reads over to the scoped
  host-selected runtime while preserving typed not-found error shapes and without
  changing mutations.
- [x] Cut mounted admin return/order-change detail and list reads over to the
  host-selected runtime while preserving `ORDERS_READ`, filters, clamped
  pagination, totals, public envelopes, actor/channel/locale/deadline context, and
  all mutation/payment/fulfillment ownership.
- [ ] Execute compile and mounted parity for the four admin post-order GET routes,
  then remove their unmounted compatibility handlers.
- [ ] Execute deadline/failure, restart, and remote-adapter evidence before status
  promotion.

## Open results

1. **Prove idempotent checkout completion.** Execute the owner command and staged
   consumer together under duplicate request, conflicting request, process-exit,
   restart, unknown lifecycle, and database contention scenarios.
   **Depends on:** compiled order/commerce crates and migrated test databases.
   **Done when:** one operation returns one placed order, inventory adoption
   resumes safely, and every mismatch or unknown lifecycle is a typed failure.

2. **Prove checkout order compensation.** Execute pending/confirmed/cancelled,
   identity mismatch, concurrent cancellation, process-exit, and upgraded legacy
   identity scenarios through the mounted commerce consumer.
   The embedded owner checks unpaid status under the Order lock. See
   [locked admission](checkout-compensation-local-context.md#locked-lifecycle-admission)
   for the payment-race regression; this does not complete mounted or remote evidence.
   **Depends on:** compiled order/commerce crates and retained checkout identity
   migrations.
   **Done when:** replay returns one cancelled owner order, paid/shipped/delivered
   states require manual reconciliation, and commerce never reads order storage
   or constructs `OrderService`.

3. **Prove checkout payment settlement.** Execute confirmed-to-paid, already-paid,
   shipped/delivered replay, mismatched collection, mismatched payment reference,
   concurrent settlement, process-exit, and restart scenarios.
   **Depends on:** compiled order/payment/commerce crates and retained checkout
   identity rows containing payment collection facts.
   **Done when:** one captured payment identity settles one order, identical replay
   is read-only, and every conflicting identity fails closed.

4. **Remove the compatibility bridge.** Cut every remaining completion,
   recovery, admin, and remote consumer over to typed identity, then delete old
   metadata identity writes, JSON indexes/generated columns, legacy executors,
   unmounted compensation/pipeline source, and `adopt_legacy`.
   **Depends on:** upgraded migration and restart evidence for the staged cutover.
   **Done when:** no production lookup or lifecycle validation depends on
   `metadata.checkout.*`.

5. **Complete the post-order domain layer.** Evolve returns into explicit
   refund, exchange, claim, and order-change resolutions with owner-controlled
   lifecycle transitions and idempotent integration boundaries; do not move
   payment or fulfillment state transitions into this module.
   **Depends on:** published payment and fulfillment orchestration contracts.
   **Done when:** each resolution has typed references, failure semantics,
   outbox behavior, and targeted lifecycle tests.

6. **Prove checkout transport parity beyond the embedded owner path.** Keep
   GraphQL, native server-function, and remote-adapter behavior aligned for
   completion, identity, result, status, compensation, settlement, and full
   recovery projections.
   **Depends on:** the commerce checkout runtime and a remote adapter test
   environment.
   **Done when:** the contract-test matrix has executable remote evidence and
   fallback behavior supports a justified status promotion.

7. **Prove mounted order projection read parity.** Mounted GraphQL, storefront,
   and admin REST complete-order and post-order reads use the host-selected
   `CommerceOrderReadRuntime` without concrete `OrderService` projection reads on
   active routes.
   **Depends on:** compiled order/commerce/server crates and mounted local plus
   remote adapter profiles.
   **Done when:** locale/filter/pagination/authorization/ownership behavior,
   deadlines, stable failure policy, restart, and remote adapter parity are
   retained as execution evidence.

8. **Remove unmounted admin post-order compatibility handlers.** The active admin
   GET routes are cut over, but the superseded functions in `admin/returns.rs` and
   `admin/changes.rs` remain compiled as rollback-compatible source.
   **Depends on:** successful compile plus mounted route parity evidence.
   **Done when:** those four unmounted GET functions are deleted, OpenAPI remains
   unchanged, and no admin mutation or orchestration route moves ownership.

9. **Keep order and commerce documentation synchronized.** Update local docs,
   manifests, registries, central status, and the umbrella commerce plan whenever
   order lifecycle, checkout snapshots, identity ownership, or projection read
   ownership changes.
   **Done when:** no stale cross-module responsibility or evidence claim remains.

## Verification

- `npm run verify:ecommerce:fba`
- `node scripts/verify/verify-order-read-port.mjs`
- `node scripts/verify/verify-order-compensation-local-context.mjs`
- `node scripts/verify/verify-order-checkout-compensation-error-context.mjs`
- `node scripts/verify/verify-order-payment-settlement-local-context.mjs`
- `node scripts/verify/verify-order-payment-settlement-error-context.mjs`
- `node scripts/verify/verify-order-checkout-owner-context.mjs`
- `node scripts/verify/verify-commerce-graphql-order-read-port.mjs`
- `node scripts/verify/verify-commerce-storefront-order-read-cutover.mjs`
- `node scripts/verify/verify-commerce-storefront-post-order-read-cutover.mjs`
- `node scripts/verify/verify-commerce-admin-post-order-read-cutover.mjs`
- `node scripts/verify/verify-commerce-admin-order-route-error-context.mjs`
- `node scripts/verify/verify-commerce-order-identity-boundary.mjs`
- `node --test scripts/verify/verify-commerce-order-identity-boundary.test.mjs`
- `node scripts/verify/verify-commerce-checkout-completion-cutover.mjs`
- `node --test scripts/verify/verify-commerce-checkout-completion-cutover.test.mjs`
- `node scripts/verify/verify-commerce-checkout-compensation-owner-boundary.mjs`
- `node scripts/verify/verify-commerce-checkout-owner-stage-boundary.mjs`
- `node scripts/verify/verify-ecommerce-typed-lifecycle-statuses.mjs`
- `npm run verify:order:admin-boundary`
- `npm run verify:order:storefront-boundary`
- `npm run verify:commerce:storefront-transport-handoff`
- `cargo xtask module validate order`
- `cargo xtask module test order`
- `cargo check -p rustok-order --all-features`
- `cargo check -p rustok-commerce --lib`
- `cargo check -p rustok-server --features mod-commerce`
- `cargo test -p rustok-order --test order_checkout_identity`
- `cargo test -p rustok-order --test checkout_order_identity_port`
- `cargo test -p rustok-order --test checkout_completion_port`
- Targeted order read-port seven-operation, locale fallback, context, error-policy,
  host-composition, admin, GraphQL, and storefront transport tests.
- Targeted staged checkout completion/adoption/replay, unknown lifecycle,
  compensation, and payment settlement tests.
- Clean/upgraded/down/reapply identity migrations on SQLite/PostgreSQL/MySQL.
- Concurrent completion/compensation/settlement, process-exit, restart, tenant
  mismatch, legacy adoption, remote profile, lifecycle, snapshot, and rollback
  tests.

No verification command was executed in this source wave.

## Change rules

1. Keep order writes and snapshots within this module; use public contracts for
   payment, fulfillment, and commerce orchestration.
2. Update local and umbrella commerce documentation in the same change as a
   cross-module order contract.
3. Update this status block and `docs/modules/registry.md` only with proven UI
   or FBA boundary changes.
4. Do not invent legacy checkout cart, hash, payment, shipping, actor, or
   provider facts during migration or adoption.
5. Keep compatibility lookup owner-local and delete it immediately after every
   production consumer uses typed identity.

## Saved inventory binding continuation (2026-10-31; source only)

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
- [ ] Complete shipment/cancel/reopen tenant/allocation/history and stock event/outbox/Index
  convergence; this return-identity slice does not prove historical unit movements or authorize
  automatic backfill, compensation, identity rotation or metadata repair.


## Selected Order locale policy (2027-01-01)

CodeGraph traced the only six consumers of the former base display-locale
helper: create, default get/list, deliver, cancel and other lifecycle
transitions. Order now imports `rustok-tenant-ports` rather than reading
the Tenant table via `rustok-api::storage_namespace`. The unused
`display_locale_on` helper was removed; other Cart/Channel namespace
read consumers remain separate work. Host composition and financial-event
composition bind one selected optional locale policy and selected optional
Flex storage participant in `OrderServiceRuntime`. A withdrawn locale
provider is not reconstructed by the owner.

Fresh Order create selects `read_for_authoring_on` on the original write
transaction before the schema generation/Order effects. Tenant owns the
live active-parent fence: shared locks permit multiple authoring transactions
while conflicting with exclusive locale replacement/deactivation; SQLite
uses its existing write admission. Selected policy verifies tenant,
nonnegative revision and enabled exact default; explicit authoring tags
must be valid canonical runtime languages and enabled in that same
projection. Invalid or disabled locale, missing/foreign/unavailable provider
and timeout deny creation. Default get/list and missing historical lifecycle
locale use the selected read-only transaction projection; saved locale
metadata and explicitly contextual reads retain their existing historical
behavior. Existing checkout/owner receipts, transaction/Outbox semantics and
all-locales cleanup are not changed. Tests without Tenant storage explicitly
select a configured test policy; no production default or local owner is
constructed. The native real Tenant fixture exercises the selected
authoring and read path.


Verification at local HEAD `d001e1c8ff` plus worktree: **131 distinct Rust
cases passed; four ignored** (Order unit, checkout completion/identity,
module, lifecycle and service suites, plus Tenant unit, SQLite integration,
module and portable tests). The real native SQLite Order fixture inserts
a script/region default, verifies the exact persisted line-title locale,
disables another language, refuses disabled/unknown/malformed language or
withdrawn policy without an additional Order, continues explicit contextual
read, confirms the existing Order and refuses new creation after Tenant
deactivation. The compensation fixture still proves effect rejection,
rollback and exact replay with an explicitly selected policy. Existing
Root Tenant migration already existed in the owner list but its dependency
descriptor was missing; restored the exact predecessor descriptor and
strengthened the stale count fixture without any new migration DDL.
Strict Order/Tenant FBA layout, locked metadata and selected source guards
passed: 71 owners / 48 ports / 103 portable pairs / 4 historical Flex
DDL-only root pairs. Direct owner runtime pair count remains zero.
The locked `mod-commerce,mod-flex` production server and Commerce admin
SSR library typechecks passed, together with affected Commerce checkout,
compensation, GraphQL parity, cancellation, inventory/adoption and returns
fixtures, Payment service fixture, both migration smoke fixtures, and the
selected Flex Standalone and server module-surface targets. These wider
integration fixtures were compiled, not executed; the 131-case local
packet above is the execution evidence. No live PostgreSQL or independent
deployed profile acceptance was performed.


## Channel-owned language transaction and frozen checkout evidence (2027-01-01)

Supersedes the preceding Tenant-language slice under the accepted Channel
language ADR. Direct scoped creation selects the exact Channel transaction
participant, verifies the returned scope and explicitly requested language
under the active namespace fence before schema/owner writes. Independent
creation uses canonical explicit locale or the neutral seed. Receipt-bound
creation uses the immutable checkout request language (Cart context takes
precedence) without a new publication grant. Both completion entry points
retain the same Order creation implementation. The public pending-creation
receipt validator rejects substituted language evidence. Context-free reads
and lifecycle projections use the saved snapshot; explicit contextual reads
are unchanged. No native provider reconstruction or Tenant language edge.
Verification status recorded in the unified plan.

### PostgreSQL live authoring transaction acceptance

Use the exact `channel_authoring_postgres` integration case
`postgres_order_channel_authoring_pins_policy_until_commit_and_rolls_back`
with an exclusively disposable `RUSTOK_ORDER_TEST_POSTGRES_URL`. Compose
the actual native Channel policy reader/writer and Order service with
transactional Outbox. The fixture installs real Order migrations and the
minimal selected Channel row migrations, not the full deployment cutover.
Pause the real localized line insertion with a fixture-only PostgreSQL
advisory gate, observe the actual backend lock relationship, and verify
that a Channel policy CAS waits for Order commit while a different Channel
in the same tenant can change independently. The committed old language
must remain exact. Subsequent disabled/invalid/mismatched authoring cannot
produce Order, line, translation or Outbox rows. Force a late Outbox
insertion failure and verify atomic rollback and the ability of the
actual Channel writer to change policy afterward. Re-read historical
Order language and accept the other Channel's own explicitly admitted
locale. No mock locale provider, full host graph or general suite.
Record executable evidence separately.

**Executed PostgreSQL authoring fence evidence, 2027-01-02.** PR
[#4974](https://github.com/RusTokRs/RusTok/pull/4974), base `68eaf094`,
code head `0b77c3cdbc126127086f9b66c3bb2e98ab7e4e3d`. The exact ignored
`postgres_order_channel_authoring_pins_policy_until_commit_and_rolls_back`
passed 1/1 on private PostgreSQL 17.12. The first run reached the real lock
witness and caught a fixture error classification: a trusted mismatched
Channel slug is an invariant refusal, not a locale validation error. The
fixture-only correction asserts that exact code; no production change.
Actual policy CAS waited for Order commit, the unrelated same-tenant
Channel CAS proceeded, the stored script/region title and sealed event
remained exact, and disabled/invalid/mismatched requests changed no rows.
A late real Outbox insertion failure rolled back Order, line, translation
and event, and the actual Channel writer could then acquire the released
fence. In a disposable local copy, substituting snapshot-only `read_in`
for `read_for_authoring_in` made the same named test fail on its exact
"actual Channel locale CAS must wait" assertion (1/1 expected failure).
The original owner source was restored and the exact positive passed again.
The preexisting selected native policy/Order case and selected checkout
lifecycle exact-identity replay case both passed (2/2 targeted SQLite).
Post-run database catalog contained only `postgres`, `template0`,
`template1`; server stopped. Latest main remained `68eaf094`. No general
test suite, whole deployment or real host middleware claim.
