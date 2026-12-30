# `rustok-payment` implementation planning




## Selected processed-event recovery and Commerce Payment root removal

The independent `PaymentProviderEventReadPort` exposes a tenant-scoped
point lookup and a trusted, bounded processed refund/chargeback worker page.
The existing Payment journal remains the sole query owner. The native
adapter enforces trusted context/deadline for exact lookup and bounded
page time; both sides validate signature, processed state, normalized
identity and strict timestamp/ID order. The consumer advances from the last
source row before filtering Marketplace metadata, including a full page of
non-Marketplace rows. A wrong tenant, event, delivery or missing authority
leaves the saved operator failure unchanged. Live observer selection is
independent and still executes before the processed checkpoint.

The host composes both early worker and serving selections from the same
optional registered capability; explicit withdrawal never creates another
owner. The duplicate direct adapter sweep is removed; backfill alone
maintains the adaptation-failure journal. Commerce removes its normal/build
Payment root in both profiles, retaining only dev fixtures. Locked metadata
and both Cargo trees confirm **71 owners / 44 ports / 97 public import pairs /
9 owner-root pairs**. Existing module installation dependencies and historical
schemas remain unchanged.

Verification: 682 distinct scoped Rust tests passed (two ignored), including
native SQLite keyset/tenant lookup, shared page proof, a full filtered worker
page followed by an equal-timestamp candidate, and the actual operator
failure row remaining unchanged for missing/foreign/unprocessed proof.
All 140 source regression fixtures, focused Marketplace contract guard,
strict Payment FBA, dependency/table guard and remediation gate passed.
Production marketplace-financial server library compiled. The actual host
selection regression was authored, not executed; no new PostgreSQL or
deployed-profile acceptance is claimed.


## Selected portable Payment provider-event observer

The normalized webhook result, live callback context, apply error, observer
trait and selected observer carrier are defined once in Payment ports.
The native Payment domain applier still runs first; dispatch completes before
the journal processed checkpoint in both ingress and recovery. This callback
does not depend on historical processed status. The public proof checks
non-nil scope and exact provider, delivery and replay identities before
dispatch; direct Marketplace reversal callbacks use the same proof before
the owner read and redact errors before persistence. The selected carrier
stops on failure and preserves the original identity for retry. The host
and worker share the defining carrier without a native Commerce observer.
Historical event journal paging/operator lookup still import Payment's
owner root; declaration counts remain 71 / 44 / 97 / 10.

Verification: 676 distinct scoped Rust tests passed (two ignored), including
the selected observer's exact identity refusal, stop-on-failure and repeat
identity, and the direct Marketplace callback's bounded diagnostic. All 140
source mutation/registry fixtures, focused observer/Marketplace source checks,
strict Payment FBA and declaration-table validation passed. Production
marketplace-financial server library check passed. The additional SQLite
provider-event smoke repeat was queued but cancelled before compilation
because parallel builds reduced free disk space to 12 GiB; no new PostgreSQL
or deployed-profile acceptance is claimed.

## Selected Marketplace Payment projection and normalized event snapshot

The paid-event inbox, Order paid listener, processed-provider paid adapter
and reversal/chargeback adapter no longer construct PaymentService. The
Marketplace financial runtime carries the existing selected
`PaymentAdminReadPort`; the early module event dispatcher and later
HTTP/GraphQL composition use one resolver with explicit withdrawal ahead
of retained bindings. The event listener, operator retry, backfill and
worker share the selected reader. The native factory stays in host
composition (and test fixtures). The processed provider paid adapter is an
explicit ingress API into the same inbox; this slice does not mount a new
webhook path or add a second financial executor.

Both collection and refund responses pass their defining public scope
validators. The paid inbox additionally proves the saved checkout/cart/
Order identity, immutable snapshot-bound order plan, customer, currency,
full captured amount and timestamp against the selected owner response
before posting financial effects. A refund reversal must find the same
completed refund in the selected collection; provider identity and exact
reversal facts are checked before writing the inbox. Missing authority is
bounded unavailability, substituted identity is a non-retryable conflict,
and no provider error payload is persisted through this read boundary.

Normalized `PaymentProviderEventSnapshot` and its existing status vocabulary
now live in Payment ports, without raw webhook bytes or storage dependencies.
No persisted status, idempotency key, or event schema was changed. Remaining
native dependencies are the event observer contract and processed-event
journal paging/recovery/operator reads; those are the next cut. Declaration
inventory remains 71 owners / 44 ports / 97 public import pairs / 10
owner-root dependencies.

Locked offline marketplace-financial packet passed 674 distinct Rust tests
(416 Commerce unit, two economics checkpoint, 37 checkout, 55 mounted
transport, 92 GraphQL parity, one reversal recovery source, nine Order
cancellation, 56 Payment owner and six Payment ports); two ignored. The
selected read regressions exercise exact context, withdrawal, foreign tenant/
ID/nested refund, bounded errors, a processed paid event with a substituted
collection and a refund event whose collection cannot attest the same
completed receipt (both refuse before any inbox write). 140 source mutations/
registry fixtures, focused Marketplace/Payment guards, strict Payment FBA,
scoped remediation and locked table pass. Marketplace-financial production
server library compiled, including the common early/late selector. The
server host selection regression was authored but not run. Seven
checkout-schema SQLite provider-event immutability, inbox, recovery and
replay smoke cases passed; 681 distinct Rust successes in total. Real
PostgreSQL and deployed-provider acceptance remain separate.


## Single selected Payment command authority

The duplicate Commerce-native Payment orchestration service and its provider
journal executor have been deleted. CodeGraph and repository-wide source
search found no production callers; the one remaining test caller now writes
its initial refund through the selected `PaymentAdminRefundCommandPort` and
verifies the Order cancellation workflow adopts the exact saved refund and
provider receipt, rather than repeating the effect. Native Payment admin
collection and refund commands and the checkout execution/compensation
capabilities remain the defining selected authorities. No new compatibility
adapter, provider journal or alternative checkout executor was added.
Provider cancellation and refund keys and existing journal metadata are
unchanged. Seven unit regressions have moved from the deleted files to the
actual Payment owner helpers and explicit refund key admission. The dead
native Payment error adopter in the checkout admin controller was removed;
the GraphQL reconciliation boundary maps selected PortError and refuses an
automatic retry hint for an unknown/refund-reserved effect.

Declaration counts remain 71 owners / 44 ports / 97 public pairs / 10
owner-root because Marketplace provider event and financial recovery
consumers still import the Payment root. The next boundary is those selected
read/event/recovery capabilities.

Locked offline packet passed 652 distinct Rust tests: 397 Commerce unit,
37 checkout, 55 mounted selected transport, 92 GraphQL parity, nine Order
cancellation, 56 Payment owner and six Payment ports. Two ignored. The
selected refund replay test compares provider operation ID, provider result
and completion timestamp before/after Order cancellation. The GraphQL test
rejects a retryable hint on an unknown selected outcome without exposing its
message. 115 provider/checkout/boundary source mutations and 25 ecommerce
registry verifier fixtures passed. Source guards now examine actual defining
owner commands and split public exports; the portable Fulfillment provider
default constant and split Pricing implementation file references are
resolved explicitly. The broader ecommerce registry verifier reaches the
pre-existing Inventory retire-unallocated contract-test profile mismatch
(`inventory.retire_unallocated_inventory_by_identity`); no missing remote
execution evidence is fabricated. Strict Payment FBA lint, declaration
table, architecture dependency guard and scoped remediation passed.
The production marketplace-financial server library and native Order
storefront SSR library compiled. Five checkout-schema SQLite migration
cases passed (three reconciliation smoke and two uncertain provider
operation cases), for 657 distinct Rust successes total. PostgreSQL and
deployed-provider acceptance remain separate.


## Selected first Payment collection binding

The checkout journal no longer imports the Payment engine or makes a
tenant-only collection existence lookup. The single selected authorization
stage presents the public Payment response with the exact identity it used
for authorization. The first binding is only admitted from PaymentReady to
PaymentAuthorized: the journal checks the saved Order and Cart, immutable
snapshot-bound order plan, customer/currency, full amount and collection
scope using the defining Payment response validator. A bare collection UUID
cannot grant a binding, including when it belongs to the same tenant.
The conditional write can only fill the empty binding cell while the
operation, lease, stage, Order and snapshot still match. Later stages may
reassert the exact saved collection ID without reopening a native lookup.
Provider response substitution or unverifiable binding requires
reconciliation, not capture or automatic unwind; a database checkpoint
failure retries the existing authorization identity. Existing pre-binding
admission fences still work from the Cart and operation metadata.

The removed native lookup had one caller (CodeGraph). Declaration counts
remain 71 owners / 44 ports / 97 public pairs / 10 owner-root; the remaining
Payment engine imports are provider operations/events and financial recovery,
not the checkout journal.

Locked offline verification: 651 Rust cases passed (403 Commerce unit,
37 staged checkout, 55 selected transport, 92 GraphQL parity, nine Order
cancellation, 49 Payment owner and six Payment ports); two ignored. The
new selected authorization regression commits real native authorization,
substitutes the cart identity in the response and verifies reconciliation
at PaymentReady with no binding or capture. The direct checkpoint refuses
bare UUIDs and missing binding, and a same-tenant distinct collection cannot
replace the canonical saved binding. The bounded Payment reconciliation
code is persisted rather than a generic pipeline code. 114 source mutation
cases, focused direct guards, strict Payment FBA lint, scoped remediation
and locked declaration table all passed. Marketplace-financial server
production library and Order storefront SSR library compiled. The scoped
checkout-schema SQLite reconciliation migration smoke passed all 3 cases
(including the refusal of an unproven first bind before admission fencing),
for 654 distinct Rust successes in total. No real deployed-provider or
PostgreSQL acceptance claim.


## Selected portable Payment admission and transactional journal fence

The checkout and Payment now use one defining admission vocabulary from
`rustok-payment-ports` backed by the unchanged event schema. The owner read
carries a bounded PortContext and request; Payment checks the actual tenant,
checkout operation and positive epoch before any extending claim. Explicit
withdrawal is authoritative and cannot construct another Commerce reader;
unwinding effects still do not consult admission. Generation zero denotes
unobserved admission, not a separate executor: it can only be adopted into
a proven current open epoch. The existing conditional claim semantics remain.

The cart-scoped generation stamp moved out of the broad native Payment
journal API into `CheckoutPaymentAdmissionFencePort<T>`. Only a host-selected
local participant may borrow the actual checkout transaction. Commerce checks
the scope-bound receipt before publishing AdmissionChanged; absent/failing/
substituted receipts roll back the checkout transition, any provider stamp
and its Outbox publication together. No separate commit or remote atomicity
claim. Mounted REST, GraphQL, native storefront, completion, reconciliation
and compensation/sweep share that selected authority. A completed operation
or operator action receipt may still be read without granting write authority.
The local journal no longer constructs PaymentProviderOperationJournal.
Its first Payment collection binding now uses the selected authorization
receipt described above; provider recovery/events remain the next cut.

The declaration inventory remains 71 owners / 44 ports / 97 public pairs /
10 owner-root. The portable Payment graph now imports the neutral event
vocabulary, not any native Payment, SeaORM or SQLx. CodeGraph traced the
former single stamp caller and the existing Commerce admission reader.
Locked offline final scoped packet passed 650 distinct Rust cases (403
Commerce unit, 36 staged checkout, 55 selected transport, 92 GraphQL
parity, nine Order cancellation, 49 Payment owner and six ports); two
ignored, no failures. Existing eight claim-rule tests retained at their
original owner location; the defining ports additionally verify foreign
tenant/operation and invalid generation. The selected fence test performs
the actual Payment stamp before substituting a receipt and verifies both
the stamp and checkout insert roll back without an admission event.
Mounted compensation explicitly withdraws the fence over its earlier
binding and verifies no Payment or Order call. 114 source mutations,
focused direct guards, strict FBA, scoped remediation and locked declaration
table passed. Marketplace-financial server production library and native Order storefront SSR library both compiled.
Real server host selection regression authored, not run; PostgreSQL and
deployed-provider acceptance remain separate.


## Selected portable checkout Payment execution and compensation

The existing execution and compensation traits, requests and CheckoutPaymentIdentity
now live in the defining `rustok-payment-ports` package, without a second
Commerce execution interface. The server host selects two independent optional
capabilities; explicit withdrawal defeats stale bare references and a missing
slot never manufactures another executor. Native factories alone own Payment
persistence, provider registry/journal, checkout admission and replay. REST,
GraphQL, the native storefront and completed checkout recovery use the same
selection. Commerce no longer passes a native registry into the payment stage.
The Order storefront SSR package no longer declares a direct Payment engine
dependency. The existing compensation snapshot and absent-collection semantics
are retained; a binding recorded in the checkout journal still requires an
exact match, cancelled status and no captured amount.

The portable checkout response proof validates exact tenant, cart, order,
customer, currency, amount, operation and plan hash, nested collection scope,
and immutable collection ID after prepare. Unverified authorization, capture
or recovery is a reconciliation outcome, not permission to compensate or
checkpoint a substituted collection. Known owner machine codes are preserved;
unknown adapter text is not persisted or logged as a machine code. The
provider journal keys and extending/compensating admission policies are unchanged.
Native Payment remains for journal/event/recovery and provider state, not for
constructing checkout executors in Commerce. Declaration counts remain
71 owners / 44 ports / 97 public pairs / 10 owner roots.
Locked offline scoped packet passed 649 distinct Rust cases (403 Commerce
unit, 36 staged checkout, 55 selected transport, 92 GraphQL parity, nine
Order cancellation, 49 Payment owner and five ports), two ignored, zero
failures. The actual completed-checkout fixture verifies a substituted
selected Payment ID is refused without a second write, and the mounted
compensation fixture verifies withdrawal beats a stale object. 114 source
mutations, focused direct guards, strict Payment FBA, locked declaration
table and scoped remediation passed. The fresh HEAD had an unrelated
unused Fulfillment-root import that prevented production Commerce
compilation; the unused import was removed. Existing unrelated stale
standalone Fulfillment typed-status / Payment local diagnostic source
assertions are not claimed as passing. Production marketplace-financial
server library and native Order storefront SSR library checks both passed. No real server-host integration,
PostgreSQL or deployed external-provider acceptance is claimed.

## Portable selected Payment commands; single mounted admin implementation

The collection create/reuse/status carrier and both administrative command
carriers now live in the defining `rustok-payment-ports` package. REST, GraphQL,
storefront and the host use authoritative optional selection with independent
slots; explicit withdrawal defeats stale objects and never creates another
native adapter. Native owner factories retain checkout admission, journal,
receipt and provider-registry identity; the host alone composes them.
The obsolete unmounted native HTTP Payment handlers and their dead error
classifiers are deleted; mounted routes use bounded typed port errors.
Command responses verify exact tenant/resource identity and refund amount.
The portable import pair already exists, so declaration counts remain
71 owners / 44 ports / 97 public pairs / 10 owner-root.
Payment root still owns checkout execution/compensation, provider events,
financial recovery and journals; those are subsequent migration cuts.
Verification: locked offline scoped packet passed 621 distinct Rust tests
(401 Commerce unit, 55 selected transport, 92 GraphQL parity, nine order
cancellation, eight return bridge, two storefront-return GraphQL, 49 Payment
owner, five portable); two ignored, zero failures. 106 source mutations,
16 direct guards, strict Payment FBA, scoped remediation, dependency/table
checks and production marketplace-financial server library all passed.
CodeGraph found the selected collection caller but its interrupted index
has unresolved references; exact source and locked metadata verify the cut.
Combined warmed native Leptos Commerce/Admin SSR packet passed 401 repeated
Commerce unit and 42 distinct Admin SSR/contract tests: 663 distinct
scoped Rust successes in this cut, two ignored. Real host test authored, not run; deployed/PostgreSQL acceptance remains open.

## Portable selected Payment read capabilities

On base `c94551431e`, Commerce directly imports existing owner DTOs and
read/write traits from the defining `rustok-payment-ports` package.
The three selected read carriers (admin, cart, order) now live in the
portable package; native factories are owner-local and composed by
the host or explicit fixtures. Authoritative optional selection
overrides stale bare and aggregate bindings. Seven GraphQL reads
use selected typed ports directly; the fake PaymentService,
PaymentError and task-local bridge are removed. The storefront
refund query uses the Order-scoped refund reader. Detail NotFound
alone maps to null; selected owner errors keep bounded static
diagnostics and typed retryability. Detached GraphQL no longer
constructs a native Payment reader. HTTP and storefront SSR consume
the same selected slots and verify responses.

Shared portable proof checks exact tenant, collection/refund identity,
Cart/Order/customer filters, nested Payment and Refund scope, known
lifecycle and bounded unique pages. Refund pages attest tenant and
Order scope explicitly, since RefundResponse lacks Order ID. The
owner and consumers apply the same proof; Cart reuse must also match
the admitted Commerce customer before returning or reusing the collection.
The native Payment root remains for command carriers, checkout execution/
compensation, provider registrations/events and journal/reconciliation
paths. No new package; FBA declaration inventory now 71 owners, 44 ports,
97 public/import, 10 owner-root. Locked offline packet passed 609
distinct Rust cases (399 Commerce unit, 54 selected transport,
92 GraphQL parity, eight return bridge, two storefront return GraphQL,
49 Payment owner unit, five portable); two ignored, no failures.
106 source mutation regressions, focused read/transport guards, strict
Payment FBA lint, scoped remediation and architecture/declaration table
checks passed. Portable normal/build tree excludes native Payment,
SeaORM and SQLx. Production marketplace-financial server library
check passed; warmed combined Commerce/Admin SSR repeat passed 399
Commerce unit and 42 admin SSR/contract tests (the separate cold SSR
build was stopped to avoid redundant target growth). 651 distinct
scoped Rust successes total, two ignored, zero failures; repeated
Commerce unit cases are not double-counted. Full server-host tests,
PostgreSQL/deployed profiles and external provider acceptance remain
separate gates. CodeGraph original
runtime queries had no resolved callers in the stale index; direct
source/import and locked dependency inspection covered the boundary.

## FFA/FBA status

- FFA status: `in_progress`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`

## Scope

`rustok-payment` owns collection lifecycle, provider registry, provider operation journals, checkout compensation, and payment execution.

Provider-operation journals are tenant-scoped at every read and lifecycle mutation.
Provider operation requests/results also pass bounded metadata/payload and reference validation at the provider SPI before external execution and durable journal persistence. Journal creation validates that the payment collection belongs to the requested tenant and that an optional refund belongs to the same tenant and collection; the database migration `m20261005_000121_enforce_provider_operation_ownership` rejects cross-tenant or cross-collection provider-operation inserts.

## Current state

The ecommerce-family implementation plan is maintained in `crates/modules/rustok-commerce/docs/implementation-plan.md#payment-workstream`.
This module is currently `boundary_ready` with the `payment.checkout` contract in `payment-fba-registry.json`. The provider SPI and webhook boundary are declared separately from this contract ID. The two Commerce workflow ports have separate identities: `payment.checkout_execution` in [the execution contract](../contracts/payment-checkout-execution.json) and `payment.checkout_compensation` in [the compensation contract](../contracts/payment-checkout-compensation.json).
- Payment storefront native client error safety: `source_ready_unvalidated`

## Milestones

1. Provider integration & webhook intake;
2. Checkout compensation & payment execution ports;
3. Capture, refund, and reconciliation execution.

## Verification

- `cargo test -p rustok-payment`
- `cargo xtask module validate payment`

## Storefront transport fallback policy

The payment storefront transport selects native server functions or GraphQL through `execute_selected_transport`. The owner facade operations `create_payment_collection`, `fetch_payment_collection`, and `fetch_refund_summary` route through their respective adapters without broad fallback.

## Change rules

All payment architectural changes must be coordinated with the ecommerce family plan in `crates/modules/rustok-commerce/docs/implementation-plan.md`.
