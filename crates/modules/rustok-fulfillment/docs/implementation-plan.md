# Implementation plan for `rustok-fulfillment`

## Publish native shipment-stock transaction participant

The defining scope, request, typed stock error, preparation and prepared
plan traits now live in `rustok-fulfillment-ports` and are generic over the
host's existing native transaction type. Native owner re-exports them,
specializes using its original SeaORM transaction, and retains the private
correlated stock token, original remaining budget and deterministic
movement/provider checkpoint transaction. The former raw `DbErr` in the
peer capability becomes a bounded storage refusal. Commerce publishes
only the selected Order/Inventory adapter, not owner factories; test
fixtures explicitly create native owners and the host composition still
selects the original native writer. No ORM/runtime in ports. Locked
normal/build Commerce graphs (standard and marketplace-financial) no
longer include Fulfillment; root declarations reduced by one. 16 portable,
120 owner unit, 22 native stock, 43 Commerce Order/Inventory reservation
and 80 Commerce Inventory cases passed, with five ignored across the full
packet and only the prior unrelated Order GraphQL conflict. Production server `mod-commerce` library compilation passed; deployment/restart separate.

## Remove alternate Commerce provider execution

The former Commerce native manual-create/provider-label facade and
journaled command wrapper have no production callers and are removed.
Current manual creation and lifecycle commands use the selected
Fulfillment owner, whose journal, carrier admission, checkpoint and native
stock transaction remain unchanged. The public `owner_port_error` helper
preserves typed owner refusal with invariant retryability forced false;
the native path re-exports it. Commerce's mounted manual creation
uses the shared complete order-history proof and exact scope validation.
15 portable, 120 owner, 13 provider-journal and 22 shipment-stock cases
passed, plus the mounted selected Order storage refusal regression. The
legacy wrapper source guards now test the only owner command path. Broader
manual-create receipt replay/admission and native shipment participant
packaging remain to be verified.

## Shared bounded order shipment history and checkout cleanup

The portable lifecycle read contract now defines the shared complete scoped
history helper, preserving the existing return refusal mapping. Commerce
removed the old one-shot checkout executor and unused journal wrapper rather
than publishing another creation protocol; retained checkout scenarios now
exercise the existing atomic, receipt-bound checkout execution port.
Detached plan/runtime constructors no longer synthesize a native shipping
reader. 35 migrated checkout integration cases passed. Provider/native
factory residuals remain; declarations unchanged.

## Portable shipment bounds and embedded return reads

The existing `MAX_SHIPMENT_STOCK_ITEMS` and
`MANUAL_FULFILLMENT_PROVIDER_ID` constants are defined in public ports,
with native re-exports preserving their existing paths and values.
Commerce's embedded return refund requires an explicit lifecycle reader
and shares its bounded full-history validation with mounted return
orchestration, rather than calling the native owner service directly.
15 portable, 120 owner, 22 shipment-stock and eight Commerce Order-return
cases passed, including refusal on missing selection before return creation.
No persistence, runtime registration, or provider semantics changed.

## Selected paid-order label recovery

Pending create-label queue projections and the queue/discovery/retry capability
now have defining public types in `rustok-fulfillment-ports`, with one
registration authority and exact scoped/keyset validation. The existing journal
re-exports the same projections. Native owner reads the queue and rechecks the
operation, saved provider/created identity and tenant/order parent before
forwarding the remaining budget to the original `retry_create_label` owner
command. The retained key, payment admission, unknown-outcome fence, receipt
and transactional commit are unchanged. No raw journal or carrier payload
crosses the worker contract. Native factory is selected only at host activation;
Commerce event listener and sweep use that same public Arc. 15 portable,
120 owner unit, 13 provider-journal, six provider SPI and 22 shipment-stock
cases passed, plus Commerce post-payment integration proving wrong actor and
substituted order/carrier refuse before mutating the retained operation.
Server production check passed; backend/deployed acceptance separate.

## Selected checkout execution and recovery

The existing `CheckoutFulfillmentExecutionPort`, four request/command DTOs,
one-authority registration binding and projection validation are defined in
`rustok-fulfillment-ports`. Native typed checkout factories re-export that same
contract and retain the atomic stored operation anchor, plan hash and lifecycle
validation. Commerce's staged execution and completed-checkout recovery receive
the same selected Arc from host composition (including explicit withdrawal).
Missing execution fails before fresh checkout side effects and does not invent
an empty set for completed recovery. A malformed selected reply requires manual
reconciliation, not compensation based on missing evidence. Other legacy
checkout/provider paths and explicit native composition are separate residuals.
14 portable and 120 native unit cases passed, with 22 shipment-stock cases
and actual guest checkout selection/withdrawal tests in Commerce. Server
production profile validation passed; cross-backend/deployed evidence separate.

## Portable lifecycle/create/recovery command contracts

The defining `rustok-fulfillment-ports` package now owns the existing
lifecycle/manual-create request DTOs, command input validation,
provider resolution and retained result shape, two registration
bindings and the selected Arc runtime carriers. Root/dto/provider
re-exports are the same types. The native owner factory still binds its
provider registry, durable operation journal and original borrowed
shipment transaction. Host composition selects the independent optional
lifecycle and create/recovery writers, refuses explicit withdrawal or
excluded Fulfillment, and constructs any default only at host composition.
Raw/mounted GraphQL and HTTP consume those selected ports; detached
manual create uses the selected Order and shipping/Fulfillment reader
rather than a local creation fallback. Checkout/provider SPI remains
native for later cuts. Runtime evidence is maintained in the
[Commerce plan](../../rustok-commerce/docs/implementation-plan.md#commerce--fulfillment-selected-lifecyclecreaterecovery-command-contracts).


## Selected shipping-option reads and administrative commands

Host composition selects the existing public optional shipping catalog read
pair independently of the optional administrative writer. Explicit absence
or disabled Fulfillment is typed unavailable and cannot synthesize native
storage, cached alternate authority, or command receipt. Cart and Commerce
HTTP/GraphQL consume the same selected capabilities. The registered writer's
permission, tenant/target/active projection validation and portable runtime
carrier now live in the defining ports package (root reexports identical
type); owner native idempotency admission, replay, CAS, transaction and
translation journal are unchanged. The portable package gains no database
or runtime dependency. See the [Commerce plan](../../rustok-commerce/docs/implementation-plan.md#commerce--fulfillment-selected-shipping-option-catalog-and-commands)
for scoped verification. Root retained for other Fulfillment lifecycle/
checkout contracts.


## Commerce selected lifecycle reader

Commerce consumes the public `FulfillmentReadPort` via one optional
host-selected capability. Native default construction stays at the
server/owner composition root; absence or explicit withdrawal cannot
manufacture a local reader. Registered readers retain complete typed
scope and deadline validation. HTTP, mounted/raw GraphQL, Order shipment
projection/cancellation and return decisions select that same reader.
The GraphQL lifecycle facade carries trusted request channel context
directly rather than ambient task-local storage. No owner SQL, projection
shape, provider write, package inventory or remote transport changes.
Verification is recorded in the [Commerce plan](../../rustok-commerce/docs/implementation-plan.md#commerce--fulfillment-selected-lifecycle-reader).


Last reviewed: 2026-10-05

## Current state

`rustok-fulfillment` owns shipping options, fulfillments, typed fulfillment items,
shipping-selection policy, and provider SPI policy. Commerce composes delivery
groups, checkout, and multi-fulfillment orchestration; it must not duplicate
fulfillment transport, selection materialization, carrier lifecycle persistence,
or fulfillment recovery queries.

The owner storefront handles seller-aware shipping selection through native and
GraphQL transports selected via `execute_selected_transport`. Selection identity is exactly `shipping_profile_slug +
seller_id`; legacy `seller_scope` is not accepted. Provider registry guards
capability, health, unavailable mode, and degraded fallback before an adapter
call, while `FulfillmentService` remains the lifecycle owner.
Provider-backed ship/reship/cancel retries are replay-safe after local persistence succeeds but journal commit is interrupted: persisted `metadata.provider_operation` identity is checked before lifecycle mutation, so recovery can complete the provider journal without duplicating the local state transition.

Checkout fulfillment create/adopt/read enters through
`CheckoutFulfillmentExecutionPort`. Commerce sends typed order-line commands from
the immutable checkout plan and receives normalized owner projections. The owner
uses the aggregate `FulfillmentService::ensure_checkout_fulfillment_set` for checkout
creation/adoption and `list_checkout_fulfillments` for reads; mounted Commerce
checkout no longer queries fulfillment persistence or constructs the service. The
aggregate ensure locks the operation anchor for its transaction, rejects persisted
child indices outside the requested dense plan, and creates only missing indices,
making same-operation retries and concurrent callers converge on one exact
fulfillment set.

Before the typed checkout-identity cutover, the legacy checkout metadata identity is storage-validated consistently across PostgreSQL, SQLite, and MySQL: a non-null `checkout.fulfillment_key` requires a non-empty `checkout.operation_id` on both insertion and metadata updates. The stronger typed identity contract is owned by `m20260925_000119_type_checkout_fulfillment_identity`, with `m20261003_000120_create_checkout_identity_anchor` adding one owner-owned operation anchor that binds the typed fulfillment set to a single order, customer, and normalized plan hash.

The root in-process checkout factory mounts
`TypedCheckoutFulfillmentExecutionPort`. Ensure and recovery reads accept
`Pending`, `Shipped`, and `Delivered`. `Cancelled` and unknown lifecycle values
fail closed with typed manual reconciliation. Typed checkout creation/adoption now
uses the aggregate `FulfillmentService::ensure_checkout_fulfillment_set` and typed
set recovery reads through `list_checkout_fulfillments`; the owner also binds
each checkout operation to one order, customer, and normalized plan hash through a
concurrency-safe identity anchor. Durable typed checkout fulfillment identity,
the operation-level anchor, and the uniqueness constraint are source-complete;
cross-backend migration, rollback/reapply, contention, restart, and mounted parity evidence remains maintainer-owned.
The typed identity cutover also treats migration rollback as a compatibility boundary: current legacy SQLite/MySQL identity guards are restored exactly, MySQL legacy INSERT protection is removed during cutover, and PostgreSQL numeric legacy indices are bounded before BIGINT conversion.
Migration sources are registry-complete: executable migrations are declared once in `src/migrations/mod.rs`. The historical unregistered `m20260713_000111_enforce_order_line_allocation` prototype is not part of the current target architecture and has been removed; allocation read-before-write concurrency remains a separate owner-path concern and is tracked independently.

Complete shipping-option active list and lookup use `ShippingOptionReadPort`;
administrative list-all uses the separate `ShippingOptionAdminReadPort`. Shipping-option translation
responses now expose a deterministic translation-resource revision. Exact-locale TranslationTarget reads and mutations retain tenant ownership at the child-query boundary by joining/filtering the tenant-owned shipping_option parent; existing-target updates use scoped update-many with one-row cardinality guards, and new-target inserts use a tenant-filtered INSERT ... SELECT. Parent-row locking plus the unique (shipping_option_id, locale) constraint remains the concurrency boundary for exact-locale CAS. The translation change journal follows the same parent-owned integrity rule: journal INSERTs derive tenant_id and shipping_option_id from a tenant-filtered shipping_options row, with exactly-one-row admission. Every bulk translation update
requires that revision when translations are supplied; a stale revision fails as a typed owner conflict
before any mutation. The module-owned admin editor round-trips all loaded translations plus the revision
so editing one locale cannot silently delete untouched locales.
Shipping-option admin create/update/deactivate/reactivate are owner-idempotent: the caller key is admitted through the shared tenant-scoped receipt ledger,
and each mutation, required translation change evidence, and completed receipt commit in one owner transaction. Storage-only `und` remains visible only
as raw persisted provenance and is excluded from runtime locale resolution and outbound admin translation
writes. Root
in-process adapters own `FulfillmentService` construction, require read policy,
preserve requested/default locale, and map owner failures to stable `PortError`.

The application host composes one `CommerceShippingOptionReadRuntime` in
`HostRuntimeContext`. Mounted GraphQL consumes it through manifest runtime data
and resolver scope. Mounted Commerce REST consumes the same runtime through
`CommerceHttpRuntime`.

The following mounted projection reads no longer construct a concrete fulfillment
service or in-process read provider inside Commerce:

- GraphQL validation, enrichment, storefront listing, single lookup, and admin
  list-all;
- REST storefront active-list;
- REST admin list-all and single lookup.

The source transport inventory has status `source_cutover_ready_unvalidated`. It
records host-composed GraphQL/REST source topology, retained filters and HTTP
envelopes, context/deadline propagation, and the absence of concrete read
construction. It explicitly records `runtime_parity_proven: false`.

Fulfillment lifecycle projection lookup, filtered list, and latest-by-order are
published through `FulfillmentReadPort`. `InProcessFulfillmentReadPort` owns
concrete `FulfillmentService` construction, requires read policy, parses tenant
identity from `PortContext`, preserves existing filter and ordering semantics, and
maps every current owner error to stable `PortError`.

Commerce publishes a separate
`CommerceFulfillmentLifecycleReadRuntime`. The default application host reuses an
externally installed runtime or constructs the in-process baseline once, caches it
in `ServerRuntimeContext`, and attaches the same typed value to
`HostRuntimeContext`. `CommerceHttpRuntime` requires that runtime.

The mounted `CommerceShippingOptionReadScope` now carries both shipping-option and
fulfillment-lifecycle runtimes for each GraphQL resolver task. The private
compatibility facade resolves `Arc<dyn FulfillmentReadPort>` from that shared
scope. Fulfillment lookup, filtered list, and latest-by-order now call the three
owner operations while leaving `query.rs` signatures and optional-not-found
behavior unchanged. The previous private concrete `FulfillmentService` field and
constructor are removed.

Admin REST fulfillment list/detail consume the same host-selected owner port. The
cutover preserves page/per-page, status/order/customer filters, owner pagination
total, detail not-found behavior, public HTTP status/code/message policy,
authenticated user actor, request locale/channel, resource correlation, and a
two-second deadline.

GraphQL lifecycle reads preserve the existing lookup `None`, list pagination and
filters, optional latest-by-order projection, compatibility error classes, tenant
identity, stable service actor, resource correlation, and a two-second deadline.
The private compatibility shim now retains the exact typed public GraphQL
message/code/retryable policy for every `PortErrorKind` instead of reducing
forbidden and invariant failures through a dynamic string. Lifecycle mutations
remain on their existing concrete or orchestration owner paths.

A locked mounted projection-parity execution contract and fail-closed capture
runner are now published. The maintainer-owned runner compares GraphQL
lookup/list/latest-by-order with admin REST list/detail, hashes normalized
projections and source files, preserves transport-specific optional-not-found
policy, and excludes credentials, raw bodies, and fulfillment metadata. No capture
has run; `transport_projection_parity_proven` and `runtime_parity_proven` remain
false.

A separate deterministic lifecycle read deadline and typed-failure harness is now
published. It mounts one scripted `FulfillmentReadPort` through the public
GraphQL and HTTP runtime seams, locks the GraphQL/REST error matrices, preserves
optional not-found, records two-second contexts for lookup/list/latest/detail, and
requires owner-message redaction. The harness has not run, so
`deadline_failure_proven` remains false. Restart, external-adapter identity, and
remote adapter execution remain separate evidence gates.

The native FFA surface remains seller/cart selection through
`ShippingSelectionPort`; it does not publish complete projection list or lookup
operations. No projection API should be added without a concrete consumer.

Shipping-selection owner payload diagnostics are source-closed / unvalidated.
Tenant parsing retains only a static failure fact and bounded context shape. All
five `FulfillmentError` variants retain only a static variant plus aggregate
text/UUID/opaque-payload shape. Raw tenant, parser, validation, transition,
resource UUID, and database payloads are not recorded. Read/write admission,
seller/profile filtering, owner delegation, severity, and public `PortError`
envelopes are unchanged. `list_seller_shipping_options` is a read operation and therefore requires canonical deadline semantics but not write idempotency; `select_shipping_option` remains the write operation and requires idempotency plus deadline semantics. Shipping-option projection and fulfillment lifecycle
read diagnostic payloads remain separate open slices.
The mounted native storefront selection path now reuses the Commerce
shipping-selection eligibility policy used by GraphQL: it performs a fresh
Fulfillment owner projection read and validates active state, currency, public
channel visibility, and shipping-profile compatibility before Cart mutation.
The native server-function adapter injects the host-selected
`CommerceShippingOptionReadRuntime`; the owner `ShippingSelectionPort` also
rejects inactive options as a conflict. This closes the stale-client/native
selection bypass without moving Commerce channel/profile policy into Fulfillment.

## Accepted conditional capability cutover

Fulfillment owns shipping and fulfillment state only for lines carrying the typed
physical-fulfillment requirement. It must reject digital lines, accept exact physical
coverage, and support the physical subset of mixed orders without manufacturing
shipping state for digital items. Fulfillment absence must not disable digital-only
Commerce. In-flight physical work and retained historical state follow the canonical
disable/reconciliation matrix in
[`docs/architecture/settings.md`](../../../../docs/architecture/settings.md).

## FFA/FBA boundary

- FFA status: `in_progress`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`
- Transport profile: GraphQL-only single-adapter; native/GraphQL admin parity is in progress.
- FBA provider contract: `fulfillment.shipping_selection` in
  `crates/modules/rustok-fulfillment/contracts/fulfillment-fba-registry.json`.
- Additional workflow contract: `fulfillment.checkout_execution` in
  `crates/modules/rustok-fulfillment/contracts/fulfillment-checkout-execution.json`.
- Published checkout execution port: `CheckoutFulfillmentExecutionPort`.
- Mounted checkout provider: `TypedCheckoutFulfillmentExecutionPort` over the
  owner execution adapter.
- Source-ready internal read boundaries: `ShippingOptionReadPort`,
  `ShippingOptionAdminReadPort`, and `FulfillmentReadPort`; these are not new FBA
  provider contracts.
- FFA admin guardrail evidence: `scripts/verify/verify-fulfillment-admin-boundary.mjs` locks the fulfillment fast boundary guardrail.
- FFA storefront guardrail evidence: `scripts/verify/verify-fulfillment-storefront-boundary.mjs` locks the fulfillment storefront boundary guardrail.
- Contract/provider evidence remains in the existing fulfillment evidence
  matrices and live-adapter files.
- Shipping-selection diagnostic source evidence:
  `crates/modules/rustok-fulfillment/contracts/evidence/shipping-selection-diagnostic-safety-source.json`.
- Shipping-option source evidence:
  `crates/modules/rustok-fulfillment/contracts/evidence/shipping-option-read-transport-parity-source.json`.
- Fulfillment lifecycle read source evidence:
  `crates/modules/rustok-fulfillment/contracts/evidence/fulfillment-lifecycle-read-port-source.json`.
- Fulfillment lifecycle mounted capture contract:
  `crates/modules/rustok-fulfillment/contracts/evidence/fulfillment-lifecycle-transport-parity-execution-contract.json`.
- Fulfillment lifecycle deadline/failure contract:
  `crates/modules/rustok-fulfillment/contracts/evidence/fulfillment-lifecycle-read-failure-execution-contract.json`.
- Source evidence and both execution contracts are unvalidated and do not promote
  status.
- Focused guards cover owner boundaries, application-host runtime composition,
  shared GraphQL resolver scope, GraphQL/admin REST lifecycle consumer cutover,
  typed public envelopes, bounded shipping-selection diagnostics, the
  projection-parity capture boundary, the deterministic deadline/failure harness,
  and the separate native selection surface.
- Compile, migrated database, mounted capture, failure-harness execution, restart,
  contention, and remote evidence remain missing.

## Shipping-selection diagnostic source checklist

- [x] Preserve the public `ShippingSelectionPort` trait, request/response DTOs,
  read/write admission order, seller/profile filtering, and owner delegation.
- [x] Replace tenant UUID parser payloads with a static parse-failure fact and
  bounded context shape.
- [x] Replace all five `FulfillmentError` payload diagnostics with a static variant
  plus aggregate text, UUID, and opaque-payload shape.
- [x] Preserve stable public code, message, kind, retryability, and error/warning
  severity.
- [x] Retain focused evidence and broad ecommerce guard coverage without claiming
  compile or runtime validation.
- [x] Share shipping-option eligibility validation between mounted GraphQL
  selection and native storefront selection; preserve one Commerce policy for
  active state, currency, channel visibility, and shipping-profile compatibility.
- [x] Inject the host-selected shipping-option read runtime into native storefront
  selection and validate before `update_storefront_context`.
- [x] Add an owner-level inactive shipping-option conflict guard to
  `ShippingSelectionPort::select_shipping_option`.
- [x] Remove raw transport error payloads from native client structured logs while
  preserving local validation messages and the stable transport failure envelope.
- [ ] Execute the focused verifier, broad verifier/self-test, fulfillment compile,
  native/GraphQL selection parity, restart, and remote-adapter evidence.

## Checkout execution source checklist

- [x] Publish typed create/adopt/read commands through
  `CheckoutFulfillmentExecutionPort`.
- [x] Keep fulfillment persistence and metadata compatibility lookup inside the
  owner module.
- [x] Mount the root in-process factory through typed lifecycle validation.
- [x] Accept pending, shipped, and delivered replay projections.
- [x] Route cancelled and unknown lifecycle states to manual reconciliation.
- [x] Guard mounted Commerce against direct construction of the legacy execution
  adapter.
- [x] Guard typed checkout identity against metadata fallback and schema drift.
- [x] Replace metadata identity with owner-owned typed persistence and a
  concurrency-safe uniqueness constraint, including an operation-level anchor
  for immutable order, customer, and plan-hash coherence.
- [x] Require checkout execution write requests to be non-empty and to form the dense zero-based set produced by the immutable Commerce fulfillment plan; preserve empty read recovery for no-fulfillment operations.
- [x] Serialize checkout fulfillment-set ensure on the operation identity anchor, reject persisted indices outside the immutable request set, and create only missing indices in one transaction.
- [ ] Execute compile, create/adopt/read, duplicate identity, lifecycle,
  process-exit, restart, contention, and remote-profile evidence.

## Shipping-option read source checklist

- [x] Publish active list and lookup through `ShippingOptionReadPort`.
- [x] Publish administrative list-all through
  `ShippingOptionAdminReadPort`.
- [x] Keep storefront active listing and complete admin listing as separate traits.
- [x] Preserve requested and tenant-default locale arguments.
- [x] Require read policy and parse tenant identity from `PortContext`.
- [x] Enforce the declared read deadline with a wall-clock timeout around all three in-process lifecycle read operations; map expiry to typed `Timeout`.
- [x] Map all current `FulfillmentError` variants to stable `PortError` values.
- [x] Export canonical root in-process factories.
- [x] Remove direct service construction from mounted GraphQL shipping-option
  validation, enrichment, listing, lookup, and admin list-all.
- [x] Inject both owner ports through application-host composition and resolver
  scope; keep standalone fallback outside the private facade.
- [x] Cut mounted GraphQL storefront list plus admin lookup/list-all over
  the host-selected shipping-option owner runtime; preserve filters, pagination,
  optional lookup-not-found, tenant binding, and authenticated admin actors.
- [x] Map mounted GraphQL shipping-option `PortError` values through the typed
  query error boundary so owner messages remain diagnostic-only.
- [x] Retain a source inventory that distinguishes complete projection reads from
  seller/cart selection without claiming runtime parity.
- [x] Add the shared runtime to `CommerceHttpRuntime` and cut REST storefront
  active-list plus admin list-all/lookup over to owner ports.
- [x] Preserve storefront currency/channel/profile filters and admin
  inactive-before-filter plus active/currency/provider/search/pagination behavior.
- [x] Preserve existing REST status/code/message policy through typed
  `PortErrorKind` mapping without owner-message control flow.
- [x] Keep mounted GraphQL shipping-option owner failures on a stable
  public message envelope; owner `PortError` messages remain diagnostic-only
  and never become client response text.
- [x] Propagate REST tenant, actor, locale, effective channel, correlation, and
  two-second deadline context.
- [x] Publish the mounted shipping-option projection-parity execution contract and capture runner.
  The fail-closed verifier and operator runbook are published with them.
- [ ] Execute the mounted GraphQL/REST shipping-option projection-parity capture and retain its immutable packet.
- [ ] Execute compile, mounted GraphQL/REST active-list/list-all/lookup parity,
  deadline, locale, channel, optional-not-found, failure, and remote evidence.

- [x] Publish the four admin shipping-option commands and the single native
  [writer binding](../ports/README.md#shipping-option-administrative-commands)
  without a dependency on Commerce or the Fulfillment engine.
- [x] Share the selected writer between REST and GraphQL. Preserve the
  tenant/principal, operation grant, idempotency key and typed owner errors;
  do not reroute a failed command to embedded storage.
- [ ] Run the mounted native-writer regression
  `commerce_fulfillment_provider_runtime::shipping_option_commands`
  (`rustok-server`) and the existing owner receipt and translation CAS tests.
- [x] Make all four shipping-option admin commands (create/update/deactivate/reactivate) durable and replay-safe through the shared owner-operation receipt ledger; changed-payload and cross-operation idempotency-key reuse conflicts fail closed.
- [x] Make provider-backed `create_label` result persistence owner-atomic: provider result facts, reserved `provider_operation` metadata, and journal `COMMITTED` transition share one Fulfillment transaction; recovery reuses the same owner boundary.
- [x] Bound durable provider-operation request/result JSON to 32 KiB at the provider SPI and journal/recovery boundaries; oversized results are rejected before external execution or recovery persistence.
- [x] Reject restricted sensitive/raw provider-result metadata keys recursively before external-result persistence or manual recovery; durable provider journal data remains limited to normalized, non-sensitive provider facts.
- [x] Apply the same restricted-key privacy guard to provider request metadata before durable journal admission, so caller-supplied operation metadata cannot persist obvious secret/raw transport fields.
- [x] Provider lifecycle calls honor the declared `PortContext` deadline; timeout is fail-closed as `reconciliation_required` for unknown external outcomes, with checkpoint failure remaining unavailable/reconciliation-required rather than retryable.
- [x] Durable provider-result writers revalidate provider ID and external reference against the journaled operation before persistence, with the same metadata/tracking safety checks used by recovery.
- [x] Create-label lifecycle recovery uses only the canonical `metadata.provider_operation.id` receipt locator; secondary label metadata cannot become an alternate provider-operation identity.
- [x] Fulfillment provider recovery rejects nil tenant/operation identities before DB lookup or mutation by reusing the provider-operation owner identity validator.
- [x] Keep provider webhook result validation aligned with canonical fulfillment persistence: normalized metadata is a bounded object without restricted sensitive/raw fields, and tracking numbers use the 100-character fulfillment limit. Tracking-webhook ingress remains planned and unwired.

## Fulfillment lifecycle read source checklist

- [x] Publish one owner `FulfillmentReadPort` for single projection, filtered list,
  and latest-by-order reads. A trusted native module registers its reader through
  [`FulfillmentLifecycleReadBinding`](../ports/README.md#shipment-lifecycle-reads)
  without linking the Fulfillment engine or Commerce.
- [x] Prefer the module binding to cached or embedded readers. Validate the
  deadline and returned projection scope at the Commerce boundary, without
  falling back to embedded storage after a selected reader fails.
- [x] Add a mounted admin REST test for the module binding with no Fulfillment
  tables, including wrong-tenant results and typed unavailability.
- [x] Preserve the existing `FulfillmentResponse`, list filters, pagination total,
  latest-created ordering, and optional latest-by-order result.
- [x] Batch-load fulfillment items for multi-row lifecycle reads while preserving fulfillment row ordering and item ordering.
- [x] Require read policy and parse tenant identity from `PortContext`.
- [x] Map every current `FulfillmentError` variant to stable owner `PortError`
  values without owner-message control flow.
- [x] Export the canonical `in_process_fulfillment_read_port` factory.
- [x] Publish `CommerceFulfillmentLifecycleReadRuntime` with public host-selected
  and in-process constructors plus a clone getter.
- [x] Allow Commerce GraphQL runtime-data construction to consume a host-provided
  lifecycle runtime while retaining an explicit in-process compatibility fallback.
- [x] Compose/cache the lifecycle runtime once in the default application host,
  preserve externally installed adapters, and attach it to `HostRuntimeContext`.
- [x] Require the typed lifecycle runtime in `CommerceHttpRuntime` and expose the
  cloned owner port for route handlers.
- [x] Cut admin REST fulfillment list and detail reads over to the owner port while
  preserving page/per-page, status/order/customer filters, owner total, and detail
  not-found behavior.
- [x] Preserve admin REST status/code/message policy through typed `PortErrorKind`
  mapping without owner-message control flow.
- [x] Propagate admin REST tenant, authenticated actor, locale, optional channel,
  resource correlation, and two-second deadline context.
- [x] Keep lifecycle mutation concrete/orchestration service construction
  unchanged.
- [x] Scope the host-selected lifecycle runtime through the existing mounted
  Commerce GraphQL resolver extension.
- [x] Cut GraphQL fulfillment lookup, filtered list, and latest-by-order reads over
  to `FulfillmentReadPort` while preserving lookup `None`, list metadata, and
  optional latest-by-order behavior.
- [x] Preserve GraphQL compatibility error classes through typed `PortErrorKind`
  mapping without owner-message control flow.
- [x] Preserve exact GraphQL public code/retryability for forbidden and invariant
  owner errors through the typed compatibility shim.
- [x] Remove the remaining concrete `FulfillmentService` read field and constructor
  from the private GraphQL compatibility facade.
- [x] Retain source evidence and focused guards that record complete source cutover
  without claiming mounted runtime parity.
- [x] Publish the mounted lifecycle projection-parity execution contract and capture runner.
- [x] Publish the deterministic lifecycle read deadline and typed-failure harness.
- [x] Add a deterministic owner unit test proving a pending lifecycle read maps through the wall-clock deadline to typed `PortErrorKind::Timeout`.
- [ ] Execute the owner wall-clock timeout unit test and the deterministic Commerce deadline/failure harness, retaining their immutable results.
- [ ] Execute the mounted GraphQL/REST projection-parity capture and retain its immutable packet.
- [ ] Prove deadline/failure injection, process restart, and remote-adapter behavior separately.
- [ ] Execute compile and remaining tenant/context/runtime evidence before any
  status promotion.

## Open results

1. **Prove checkout fulfillment identity and replay.** Execute create/adopt/read,
   duplicate key, partial set, concurrent create, process-exit, restart, and
   upgraded metadata scenarios through mounted Commerce.
   **Depends on:** compiled crates and migrated databases.
   **Done when:** one immutable plan produces one exact fulfillment set and every
   conflicting, cancelled, unknown, or duplicate identity fails closed.

2. **Prove mixed-cart and multi-fulfillment edge cases.** Cover seller-aware
   selection, partial shipment/delivery, reopen/reship recovery, remaining
   quantity, and grouped checkout interactions.
   **Depends on:** order-line and Commerce delivery-group contracts.
   **Done when:** targeted tests cover valid and rejected transitions for mixed
   carts and multiple fulfillment records.

3. **Wire production carrier adapters through the provider registry.** Add
   production-like quote, label, cancellation, tracking-webhook, and replay-safe
   behavior through guarded provider seams.
   **Depends on:** approved credentials, webhook ingress, and deployment secret
   management.
   **Done when:** execution proves degraded fallback and typed adapter errors while
   `FulfillmentService` remains the lifecycle owner.

4. **Prove mounted shipping-option transport parity.** Execute active list,
   administrative list-all, and lookup through mounted GraphQL and REST consumers
   against the same owner projections. Native seller/cart selection remains a
   separate contract and needs no complete projection surface without a consumer.
   **Depends on:** compiled fulfillment/Commerce/server crates and mounted
   transport fixtures.
   **Done when:** GraphQL and REST retain locale/channel/deadline context, expose
   equivalent projections with correct active/inactive semantics, preserve public
   envelopes, and no mounted projection transport constructs a concrete read
   service or provider.

5. **Prove mounted lifecycle read parity.** Run the locked capture contract against
   GraphQL lookup/list/latest-by-order and admin REST list/detail through the
   host-selected `CommerceFulfillmentLifecycleReadRuntime`. Retain the immutable
   projection-parity packet, execute the deterministic deadline/failure harness,
   then retain restart, external-adapter identity, and remote-adapter evidence as
   separate packets.
   **Depends on:** compiled fulfillment/Commerce/server crates, mounted fixtures,
   and tokens with `fulfillments:read` plus `orders:read`.
   **Done when:** projection parity, tenant/filter/pagination, optional-not-found,
   typed public failures, deadlines, and redaction are retained before wider
   runtime behavior is promoted, without concrete Commerce read construction or
   secret/raw-payload retention.

6. **Execute remote contracts.** Turn shipping-selection and checkout-execution
   matrices into provider execution before promoting beyond `boundary_ready`.
   **Depends on:** a remote adapter environment and a Commerce consumer.
   **Done when:** deadline, idempotency, typed-error, identity, and fallback parity
   are proven.

## Verification

- `npm run verify:fulfillment:admin-boundary`
- `npm run verify:fulfillment:storefront-boundary`
- `node scripts/verify/verify-fulfillment-shipping-selection-diagnostic-safety.mjs`
- `node scripts/verify/verify-ecommerce-public-port-error-safety-v2.mjs`
- `node scripts/verify/verify-ecommerce-public-port-error-safety-v2.test.mjs`
- `node scripts/verify/verify-commerce-checkout-owner-stage-boundary.mjs`
- `node scripts/verify/verify-ecommerce-typed-lifecycle-statuses.mjs`
- `node scripts/verify/verify-fulfillment-shipping-option-read-port.mjs`
- `node scripts/verify/verify-fulfillment-lifecycle-read-port.mjs`
- `node scripts/verify/verify-commerce-graphql-query-fulfillment-context.mjs`
- `node scripts/verify/verify-fulfillment-lifecycle-transport-parity-capture.mjs`
- `node scripts/verify/verify-fulfillment-lifecycle-read-failure-contract.mjs`
- `node scripts/evidence/capture-fulfillment-lifecycle-transport-parity.mjs`
- `node scripts/verify/verify-commerce-shipping-option-transport-parity-inventory.mjs`
- `node scripts/verify/verify-shipping-option-read-transport-parity-capture.mjs`
- `node scripts/evidence/capture-shipping-option-read-transport-parity.mjs`
- `node scripts/verify/verify-commerce-admin-shipping-option-error-context.mjs`
- `node scripts/verify/verify-commerce-admin-shipping-http-error-safety.mjs`
- `node scripts/verify/verify-commerce-storefront-auxiliary-http-error-safety.mjs`
- `node scripts/verify/verify-commerce-graphql-shipping-option-typed-error.mjs`
- `node scripts/verify/verify-commerce-graphql-shipping-enrichment-typed-error.mjs`
- `npm run verify:ecommerce:fba`
- `npm run verify:ecommerce:provider-spi-evidence`
- `cargo xtask module validate fulfillment`
- `cargo xtask module test fulfillment`
- `cargo check -p rustok-fulfillment --all-features`
- `cargo check -p rustok-commerce --all-features`
- `cargo test -p rustok-commerce --test fulfillment_read_port_failure_contract -- --nocapture`
- `cargo test -p rustok-fulfillment execute_fulfillment_read_maps_wall_clock_timeout_to_typed_timeout -- --nocapture`
- Targeted checkout fulfillment identity/lifecycle/restart/contention tests.
- Targeted shipping-option GraphQL/REST parity, context, error, and remote tests.
- Targeted fulfillment lifecycle owner-port and mounted GraphQL/REST query tests.

No verification or capture command was executed in this source wave.

## Change rules

1. Keep shipping selection, shipping-option projections, fulfillment lifecycle,
   checkout fulfillment identity, and carrier policy in this module.
2. Update local documentation, contracts, `rustok-module.toml`, and the umbrella
   Commerce plan with a delivery/provider contract change.
3. Update status blocks and `docs/modules/registry.md` only with proven FFA/FBA
   boundary changes.

## Prepared shipment stock continuation (2026-11-01; source only)

- [x] Publish F-owned prepare/apply protocol, opaque locked-snapshot correlation, decreasing
  budget and explicit Noop versus Unconfigured semantics; header-only fresh Ship is unknown.
- [x] Keep native stock/proof/progress/provider checkpoint on one caller transaction, with
  selected Order preparation composed by C before carrier and without a new F peer dependency.
- [x] Add owner pending-only cancel, literal-key/current-context local recovery without carrier,
  pending/null provider claims and durable deliver/reopen kernel response receipts.
- [x] Bound creation/complete projections to 1024 items; refuse oversized retained work without
  truncation/deletion and bound batched child SQL reads without introducing N+1 projections.
- [x] Register forward-only F121 after F120 and align raw fixtures/runtime recovery with its
  Pending-only/null-outcome admission, shared unresolved fence and explicit same-key no-effect
  requeue. Preserve/CAS retained success references; never automatically reclaim ERROR.
- [ ] Coordinate drained old-writer rollout of I025/F121; both migrations are unexecuted.
- [x] Correct key/payload replay, bounded provider pinning/collision admission, monotonic late
  outcomes and nullable timestamp reopening; retain root/read/receipt/native-commit budgets.
  Fresh registry preflight refuses known-uninvoked work before claim. Delivered reship correlates
  a movement-free scope and literal key without stock-peer dependencies. Only explicit matching
  success resolution promotes quarantine and preserves completion time; F121 preserves retained
  result/reference facts. Native create-label Succeeded resumes its saved-result local commit,
  not an early acknowledgment; no second carrier invocation is allowed.
- [ ] Compile and execute 22 leaf F owner definitions, 4 focused internal current-schema/outcome
  cases and affected existing fulfillment/serialization/provider and Commerce GraphQL parity
  suites; none were run here. The source-guard companion's 30 cases are also unrun.
- [ ] Execute PostgreSQL/SQLite rollback/contention, known/unknown carrier outcome, restart and
  selected/mounted/remote-owner recovery evidence; finish event/outbox/Index convergence.

See the [owning amendment](../../../../DECISIONS/2026-10-21-shipment-stock-port-and-return-restock.md#shipment-identity-and-native-movement-provenance-amendment-2026-11-01)
and [source handoff](../../rustok-commerce/docs/implementation-plan.md#shipment-stock-provenance-source-evidence).
Product step 8 and runtime readiness remain open; source guards are not behavioral proof.

## Native stock outbox continuation (2026-11-01; source only)

- [x] Preserve F consumer/lifecycle ownership while the native I implementation appends its
  canonical root invalidation on the supplied stock/proof/progress transaction. No new F
  dependency, contract field or host publisher; publication failure requires rollback.
- [x] Keep rolled-back preparation and movement-free/replay paths free of event publication;
  I's final elapsed gate includes event IO. Descriptive global quantities are not event deltas.
- [ ] Compile/run the additional 9 C physical, 5 pure I, 2 Outbox and 10 Node definitions;
  all are unrun, alongside the prior shipment/recovery packet.
- [ ] Execute PostgreSQL/SQLite rollback/contention and actual relay/Search/remote-owner
  delivery; normal reservation notifications, generic Index and Product step 8 remain open.

[Inventory API](../../rustok-inventory/CRATE_API.md#native-stock-outbox-2026-11-01-source-only)
and [source handoff](../../rustok-commerce/docs/implementation-plan.md#native-stock-outbox-continuation-source-evidence).
No carrier/Order/financial/C-checkpoint distributed atomicity or new migration is implied.
