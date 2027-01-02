# RusToK ecommerce implementation plan

## Storefront cart context API comparison

Commerce exposes the [paired cases](../tests/fulfillment_read_port_failure_contract.rs).
Cart owns the persisted state. The tests use its selected storefront port
and observe the result through its service. The fixture supplies an active
saved channel, a selected locale policy, guest request scope and distinct
page language. Each direction gets a fresh SQLite store.

```sh
cargo test --locked -p rustok-commerce --test fulfillment_read_port_failure_contract rest_and_graphql_cart
```

- `rest_and_graphql_cart_reset_use_saved_channel_not_page_language` starts
  once with REST and once with GraphQL. After every `POST /store/carts/{id}`
  or `updateStorefrontCartContext`, check the acknowledgement, Cart owner
  state and opposite read through `storefrontCart` or `GET /store/carts/{id}`.
  A null locale selects the saved channel default `sr-Latn-RS`. Store context
  returns that exact tag. The [Cart key](../../rustok-cart/ports/src/context_projection.rs)
  is `sr-latn-rs` on both wires and in storage. Explicit `en` selects English.
  Omission preserves the previous value. The page
  language `ru-RU` cannot override either. Email supports set and clear.
- `rest_and_graphql_cart_refuse_invalid_scope_without_partial_changes`
  exercises missing and wrong guest credentials on reads and writes,
  then an unsupported locale with a valid credential. Verify denial codes,
  absence of protected data, unchanged email, locale, binding and update
  time after each rejected write. Retry a valid command as the holder.

On 2027-01-02 at `a8af0e44dc` plus these working-tree changes, both cases
passed together with
`cargo --config 'profile.test.package."*".opt-level=0' test -j 1 --offline --locked -p rustok-commerce --test fulfillment_read_port_failure_contract rest_and_graphql_cart`.
Each passed alone with `--exact` in the same binary. The first run caught
an incorrect lowercase expectation for the context tag in both tests.
The corrected checks assert the two representations independently.
Both write directions preserved the saved channel and EUR currency. All
six rejected writes left the owner update time and data unchanged.

This comparison covers an empty guest cart. Checkout, payment, physical
delivery, durable events, command replay and installed browsers remain
outside these two cases.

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

## Selected Payment read runtime and projection proof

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
paths. At this read-only checkpoint the duplicate native write module and
stale command guards remained; the subsequent command cut above removes them. No new package; FBA declaration inventory now 71 owners, 44 ports,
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

## Leptos order-change selected contract and executor parity

On base `c94551431e`, the Leptos Commerce admin serving SSR list and
cancel now select Order read/post-order command ports from authoritative
optional host slots. The active SSR apply delegates to the existing
Commerce OrderChangeOrchestrationService with the same selected Order
and Payment collaborators as GraphQL/REST; it can no longer bypass
exchange refund permission or effect receipt identity. Apply and cancel
derive shared input/actor-bound retry keys in the owning Commerce
service. The earlier UI-only generated key was not honored by either
transport and is removed. GraphQL continues to serve CSR and Next with
the same schema; no browser/SSR fallback is added.

Native SSR requires trusted actor/tenant/request scope and the selected
effective Commerce module-policy reader; port context carries locale,
channel, claims and deadline. The selected projection and cancel/apply
response scope use the portable proof, and the mapped errors expose
only bounded static diagnostics. The unreachable duplicated Order
implementation in the non-SSR client file was removed. Its three
behavior tests are now in the actual SSR suite; explicit selection,
withdrawal, Payment admission and retry fixtures exercise the live path.

Order is dev-only in both Commerce backend and Commerce Admin SSR;
the locked SSR normal/build tree contains only Order ports; the
hydrate normal/build tree contains no backend Order/Commerce package.
All apply branches now verify exact bound Order/type/state and cancel
shares one response proof across SSR, GraphQL and REST. Backend FBA
declarations remain 71 owners, 44 ports, 96 public/import, 10 owner-root;
the UI package is a separate surface, not another declaration decrement.
106 source mutation regressions, the relevant direct source guards,
remediation and locked architecture/table checks passed. Hydrate WASM
typecheck and production marketplace-financial server library
compilation passed. Final locked/offline scoped packet: 594 distinct
Rust successes (399 Commerce unit, 53 selected transport, 92 GraphQL
parity, eight return bridge, 42 Leptos admin SSR/contract); two ignored,
zero failures. The moved list/cancel/permission cases, exact replay,
selected/withheld admission, exchange refund permission, context proof
and command reply proof passed. CodeGraph traced the native endpoint
definitions and operation references, but its post-edit index was
stale; direct source and locked dependency inspection covered the
remaining caller/import scope. Full embedded-host test, PostgreSQL
deployment and remote E2E are not claimed.

## Selected Order command runtime and backend root removal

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
10 owner-root pairs. At that backend checkpoint, the separate Leptos SSR client still had direct
OrderService access; the subsequent transport cut above replaces it.
This is not deployed-profile acceptance.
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

## Direct GraphQL Order read and scope proof

On base `c94551431e`, removed the GraphQL OrderService masquerading
facade, raw OrderError conversion and task-local read bridge. All ten
Order/return/change resolver call sites use the six selected public
projection reads directly; storefront return admission uses the same
selected authority and verifies identity before customer ownership. The
mounted runtime, explicit host input and detached fixtures resolve the
same capability; absence wins over stale bare/runtime providers and
never constructs a local owner. GraphQL order-shipment, return decision,
order change and return completion read dependencies now use that same
selection; native reads are composed only by the host or an explicit
fixture. Trusted actor, claims, resolved channel/locale and deadline
remain intact even without a task-local extension. Admin order detail
resolves tenant admission before the first owner call. Shared portable
producer/consumer proof rejects foreign resource/tenant/customer/order,
substituted lifecycle, nested scope, duplicate or out-of-bound page
identities and mismatched filters. Typed owner errors are mapped directly
to bounded static GraphQL envelopes; only detail NotFound is null.
Declaration counts unchanged: 71 owners, 44 ports, 96 public/import,
11 owner-root. Remaining native Order dependency is command runtime
composition/carrying and explicit detached command factories.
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


## One selected post-order executor (retired native duplicate)

On base `c94551431e`, CodeGraph confirmed that the redundant
`PostOrderOrchestrationService` was reachable only through an uncalled
embedded change entrypoint and detached tests. Removed the old executor
and the direct native Order construction, including the old change
constructor/entrypoint. Shared post-order request/response DTOs and
bounded validation/owner PortError remain in `post_order.rs`. All REST,
GraphQL and bridge fixtures now use the selected return-decision and
order-change orchestration built from the actual Order/Payment/Fulfillment
ports. Exchange refund terms are always bound to the Order receipt,
without a REST-only toggle; changed terms under the same key conflict
before the Payment command. Refund decisions require a complete selected
shipment projection before creating the return, reuse that verified
history for valuation, and never create a pending return on withheld or
substituted shipment authority. The existing Payment refund creation key
and exact replay remain unchanged.

Removed obsolete native Order/Payment/PaymentOrchestrationError variants
from the shared post-order result, dead raw Order HTTP/GraphQL mappers
and unused raw Order diagnostic identity helper. The Commerce return
completion journal now maps its own storage error through the existing
typed journal mapper instead of pretending to be an Order storage error;
the public operator storage code is preserved. All transport diagnostics
use bounded static envelopes. Tests formerly exercising duplicate
execution now compose the actual selected ports; duplicate unit coverage
already resides in the selected service, malformed-refund parser coverage
was moved, and an unconditional receipt fingerprint regression was added.
No new dependency edge: 71 owners, 44 ports, 96 public/import, 11 owner-root.
Locked offline packet: 570 distinct scoped Rust successes (396 Commerce
unit, 51 transport, all 92 GraphQL parity, eight return bridge, two
storefront return GraphQL and 21 Order unit), three ignored. The mounted
shipment refusal fixture was updated to assert no return intent, then
exercised exact selected Payment receipt replay; its targeted rerun
passed. All transferred/replacement unit tests passed in the final
Commerce library suite. 106 source mutation regressions, 14 direct
boundary guards, the standalone Rust transport guard, architecture/table
and scoped remediation checks passed. CodeGraph finds no former
PostOrder executor or native Order error identity helper. Locked production
server `commerce-marketplace-financial` library compilation passed.
Next: GraphQL Order read shim currently rewraps typed selected
`OrderReadPort` results in native OrderError; remove this compatibility
facade and its raw error bridge, then move remaining native command
runtime carriers out of the Commerce serving graph. The remaining
Payment-specific legacy module is a separate owner boundary.


## Selected checkout Order projection for marketplace paid-event recovery

On base `c94551431e`, MarketplacePaidEventInboxService no longer
constructs OrderService or carries a native Order runtime. It reuses
`CheckoutOrderProjectionReadPort` with the exact persisted checkout
operation, Cart and Order identifiers, frozen locale/fallback/channel
and a bounded service context. The existing owner projection verifies the
durable identity; the consumer validates exact tenant/Order/lifecycle
and the frozen plan and snapshot binding before posting any financial
effect. Missing owner or retryable failure leaves a retryable inbox
entry, while contradictory evidence is operator-review, with a bounded
static error instead of raw owner diagnostics. Completed replay returns
the saved inbox state before a live owner read.

The activated host selects one projection (including explicit absence)
for checkout, domain-event inbox, recovery worker and operator retry;
HTTP/GraphQL binds it to the same financial runtime. No native fallback
is inferred for an independently registered Order authority. The unused
native runtime forwarding methods are removed from every financial
consumer; explicit fixture composition supplies the real owner adapter.
No new module pair: 71 owners, 44 ports, 96 public/import, 11 owner-root.
Locked offline `marketplace-financial` packet: 514 successes (411 Commerce
unit including the selected projection refusal and exact context test,
two economics checkpoint cases, all 92 GraphQL parity cases, one reversal
source case and eight return bridge cases); no failures or ignored cases.
The capability, architecture, table and scoped remediation guards passed.
CodeGraph traces both server composition paths to the same selected
read; the old native forwarding symbol is absent. Server activation
selection/withdrawal regression authored, not executed. Locked production
server library with `commerce-marketplace-financial` compiled.
Next post-order cut: CodeGraph found no production caller of the old
`OrderChangeOrchestrationService::apply_order_change` compatibility
entry, which is the last serving-source caller of
`PostOrderOrchestrationService`. Its remaining callers are detached
return bridge tests. Replace those with the existing selected
return-decision and change orchestration paths, then retire the redundant
native service and raw error branches instead of creating another contract.


## Selected Order cancellation transaction and compensation participant

On base `c94551431e`, ordinary admin cancellation no longer constructs
OrderService, handles raw OrderError or uses a root-native callback type.
HTTP and mounted GraphQL select an optional native-transaction-generic
Order cancellation port from the host. It provides both admission and the
final owner transition; Commerce validates exact tenant/Order before
peer effects, and exact cancelled state on reply. The existing peer
Fulfillment/Payment saga and completed checkout Inventory release remain
ordered; the latter uses the public generic participant within the locked
Order transaction, not a second transaction or writer. The separate
unpaid checkout compensation path uses the same portable saved-scope
shape and a generic compensation participant. Host composition invokes the
Order-owned factory directly; the Commerce native factory was removed.
Refusal/withdrawal precedes peer effects, and cancellation replay runs no
second stock release. Declaration counts unchanged: 71 owners, 44 ports,
96 public/import, 11 owner-root. Remaining Order root use is in other
post-order/marketplace runtime surfaces and native command carriers.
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


## Selected paid-label admission and write-once checkout Order binding

On base `c94551431e`, the paid-label sweep has no direct DB connection or
native Order service. It consumes the host-selected portable paid subset
reader, groups unique Order IDs by tenant within a bounded page, and
validates exact returned tenant/subset/uniqueness before invoking any
Fulfillment recovery command. The owner retains its single exact status
`paid` query, not later shipped/delivered states. The worker requires
both activated Order admission and Fulfillment recovery; withdrawal
overrides stale server authority. No inferred native read for an
independently registered Order owner.

The checkout operation journal no longer queries the native Order root
for a tenant-existence boolean. The selected lifecycle identity reader
proves the exact persisted tenant, operation, Cart, Order and immutable
snapshot before Inventory adoption and first order_created checkpoint.
The initial journal binding uses an empty-column CAS at that exact stage;
later checkpoints reassert the already saved Order ID with an equality
CAS and cannot rebind it. Typed owner unavailability/refusal is bounded
and after-owner-commit handling preserves exact identities for retry or
reconciliation; no metadata-derived operation identity is accepted.
The native compensation transaction's distinct exact recovery participant
remains for the next cut. Retired unused OrderService existence and paid
wrappers; native paid helper is private. No declaration count change:
71 owners, 44 ports, 96 public/import, 11 owner-root.
609 scoped Rust successes (395 Commerce unit, three paid-label, 36
checkout including the write-once binding case, 51 owner transport, all
92 GraphQL parity, 21 Order unit and 11 portable), three ignored.
100 source mutation cases passed; strict FBA, architecture/table and
remediation gates passed. CodeGraph now finds no root existence wrapper
and verifies that the exact identity proof is called before adoption and
on first journal checkpoint. Locked production server `mod-commerce`
library check passed.


## Select checkout creation and confirmation with durable identity

On base `c94551431e`, Commerce no longer constructs OrderService or the
native checkout identity reader in its staged creation/confirmation.
It consumes the selected lifecycle bundle and projection from the host;
HTTP, mounted GraphQL and detached fixtures use the same path. The
Order owner observes the exact stored operation/Cart/Order identity
before creation, returns actual persisted identity (not a synthetic
consumer snapshot), and validates the canonical frozen request digest.
A shared response proof checks identity, pending state, tenant, scope and
frozen monetary totals; recovery uses the same selected projection.
Inventory adoption/checkpoint still precedes the independent Order
confirmation command. Confirmation proves actual owner identity rather
than trusting free-form metadata and rejects changes to economics or
scope before payment_ready. A missing lifecycle binding blocks fresh
checkout but permits exact completed replay with other read authorities.
The consumer-side raw OrderError mapper was removed in favor of the
existing bounded public PortError path, with stable earlier codes
returned by the native adapter. No new module edge; the production
Commerce root still has other native Order cancellation/post-order work.
Strict FBA/architecture/table checks passed, counts 71 / 44 / 96 / 11.
608 scoped Rust successes: 395 Commerce unit, 35 checkout, 51 owner
transport, all 92 GraphQL parity, 21 Order, four native checkout
completion/projection/lifecycle and ten portable cases; three ignored.
Actual owner exact create/confirm replay, forged digest, Cart and amount
refusal passed. The mounted fixture verifies explicit lifecycle
withdrawal and historical completed replay. 92 source mutation regressions
passed plus the stage/admission/identity/architecture source guards.
CodeGraph now traces the creation command to the native Order adapter,
not Commerce, and active checkout files contain no native Order imports.
Locked production server mod-commerce library compilation passed.
Next: the remaining direct Order read in paid-label/reconciliation and
transactional cancellation are separate owner cuts. CodeGraph confirms
that the older all-in-one `CheckoutCompletionPort` has no production
callers in this checkout, only defining exports and tests; classify its
published registry before retiring the unused writer, preserving any
read-only receipt/status contract that has actual consumers.


## Select the read-only checkout Order projection

On base `c94551431e`, `rustok-order-ports` defines a single
`CheckoutOrderProjectionReadPort` with explicit expected Cart and Order
IDs under the durable checkout operation. The native Order reader proves
the exact persisted tenant/operation/Cart/Order relation and returns a
bounded full owner projection. The shared portable check rejects a
substituted tenant/Order and unknown lifecycle both at owner and Commerce.

The real host selects the registered or explicit optional projection;
withdrawal takes precedence over a cached or built-in factory. The actual
HTTP, mounted/raw GraphQL, staged and completed receipt paths use that
same reader; missing reader refuses before new effects and cannot be
reconstructed for a finished receipt. Order creation and confirmation
still use native services and the actual Inventory adoption journal.
Removed the uncalled legacy recovery writer, dual-hash helpers and resume/
confirmation branch; retained active bounded read diagnostics and
owner error mapping. The prior write-only source reviews are historical;
source guards now target the selected read and prevent writer revival.
Counts unchanged: 71 owners, 44 ports, 96 public/import, 11 owner-root.
606 scoped Rust successes (394 Commerce unit, 35 checkout, 51 owner
transport, 92 GraphQL parity, 21 Order unit, three owner checkout projection/
completion and 10 portable); three ignored, no failures. 91 source mutation
regressions passed (8 checkout cutover, 5 identity and 78 public error
safety); the previously stale Channel error guard now checks its real
static denial. Strict Order FBA and architecture/table checks passed.
The unrelated broad typed Fulfillment lifecycle source guard still has
older drift. CodeGraph now finds no definition of the retired writer.
Locked production server `mod-commerce` library compilation passed.
Creation and confirmation were subsequently selected as recorded in the
section above. The actual creation before Inventory adoption and
confirmation ordering is retained.


## Select Order checkout settlement and retire unmounted compensation

On base `c94551431e`, the production host chooses the existing portable
`CheckoutOrderPaymentSettlementPort` through the Order registration or an
explicit optional binding, falling back to native construction only at the
host when neither is present. Explicit absence is authoritative. HTTP,
mounted/raw GraphQL and detached fixture composition carry that selection;
the stage pipeline no longer creates a concrete settlement owner. Fresh
checkout requires the writer before Cart/payment/order effects, while an
already completed checkout can be read via the existing receipt path
without it. The selected result must match tenant, Order, paid lifecycle,
payment reference/method and current checkout economics/scope before the
durable stage checkpoint; contradictory responses require reconciliation.

Removed the unmounted Commerce one-shot compensation executor; CodeGraph
found zero callers, and the active module path has always been the
sanitizing owner-port flow. Eleven dynamic conflict/manual-reconciliation
messages in that actual flow are now bounded static reasons. The journal
sequencing, Payment/Order/Inventory owner proofs and atomic Cart release
remain unchanged. Source guards inspect the executable flow; the old
source-reviewed evidence is historical, not re-labelled runtime proof.
The identity, dependency inventory and strict Order FBA checks pass.
Counts remain 71 owners, 44 ports, 96 public/import, 11 owner-root because
Order creation/confirmation/recovery and transactional cancellation still
need migration. The stale admin error-context guard was updated to check the actual
selected commands and current reconciliation routes, and passes. The
separate Inventory invocation-trace guard still reports older drift.
602 scoped Rust tests passed (393 Commerce unit, 35 checkout, 51 owner
transport, 92 GraphQL parity, 21 Order and 10 portable), three ignored.
The prior GraphQL Order conflict was a stale fixture: Fulfillment already
projected the Order to delivered. The fixture now verifies that truth and
that redundant manual ship/deliver commands separately refuse; production
transitions are unchanged. Completed exact replay with a withheld settlement
writer and fresh refusal are verified in the mounted GraphQL fixture.
12 source mutation regressions and the six focused source guards passed.
Locked production server `mod-commerce` library compilation passed.
The real selected/withheld server-host test is authored but not executed: its
cold Wasmtime/Cranelift test build was interrupted intentionally in favor
of the production compile; mounted GraphQL and Commerce host-selection
regressions ran successfully.


## Consume defining Order public contract package

On base `c94551431e`, Commerce uses the existing portable Order
read/admin/post-order DTOs and selected trait identities directly,
including the newly relocated identity, compensation, completion and
settlement contracts. The mounted sanitizing compensation and settlement
adapters remain authoritative; the staging code still uses native Order
creation/recovery and transactional cancellation pending the next cut.
No second checkout executor or legacy adoption contract was introduced.
Portable package and strict layout checks passed; summary now 71 owners,
44 ports, 96 public/import and 11 owner-root. The stale identity source
guard now checks active mounted compensation and the owner's real
read-by-operation, read-by-cart and bind methods, not the obsolete
adopt-legacy operation. Locked offline package passed 472 scoped Rust
cases, one ignored, zero failures; 12 source regression cases passed.
The prior GraphQL parity conflict was not rerun. The locked production
Commerce marketplace-financial library check passed. Native server/deployed
profile and restart acceptance remain separate.

Next cut: publish and select Order checkout creation/confirmation/recovery
at host composition. Settlement selection and removal of the unmounted
compensation executor are complete as recorded in the section above.
Native transactional cancellation remains a separate boundary.
The read-only projection cut and removal of unused recovery writer are
now recorded above. Keep the actual creation/confirmation journal and
Inventory adoption order when selecting their native owner commands.



## Remove Commerce → Fulfillment runtime root dependency

On base `c94551431e`, the selected shipment-stock participant now uses
the Fulfillment-defined generic native transaction contract, with the
same owner-scoped immutable facts and private native correlated token.
Commerce implements only the adapter to selected Order/Inventory
capabilities. The native Fulfillment root is a dev dependency for
explicit fixtures, not a normal/build dependency. The old public
`fulfillment_service` / `fulfillment_admin_command_runtime` factories
exist only in shared test composition; the host remains the sole
production native writer factory. Mounted GraphQL/HTTP no longer cache or
default a Fulfillment provider registry inside Commerce; selected command
bindings are authoritative. The native query-error conversion has been
removed; the selected typed public Fulfillment read mapper is the only
query error path. Standard and marketplace-financial locked normal/build
graphs exclude Fulfillment even transitively. Production Commerce library
check passed. Architecture/table, query and selection source guards and
59 mutation cases passed. The summary is now 71 owners, 44 ports, 95
public/import and **11 owner-root**. 858 distinct scoped Rust successes:
392 Commerce unit, all 35 checkout, 51 owner/transport, 91 GraphQL parity,
80 Inventory, eight Order cancellation, 43 Order/Inventory reservation,
120 Fulfillment unit, 22 native stock and 16 portable (including generic
transaction compile proof). Five ignored; the previously reproduced Order
ship/deliver GraphQL conflict is unchanged. CodeGraph confirms the defining
trait in ports and the sole production native writer composition in the
server; other native factories are test fixtures. Production server `mod-commerce` library compilation passed; PostgreSQL/deployed restart acceptance separate.

## Single Fulfillment owner command path (facade removal)

On base `c94551431e`, removed the unused Commerce compatibility
Fulfillment facade, its native manual-create implementation, the redundant
journaled lifecycle wrapper and the provider registry create-label wrapper
(1,308 removed lines in the four source files). The actual production
manual create, lifecycle commands and paid-label recovery already route
through the selected owner; no second executor or carrier journal remains
in Commerce. The remaining orchestration error holds only public owner
refusal and local validation. Recovery preserves the operator's literal
context and key; the conservative invariant retry disposition is defined
in public Fulfillment ports and native re-exported. Mounted REST and
GraphQL manual create share one selected assembler and the bounded portable
shipment history proof. Exact tenant/order/item and option identity,
non-duplicated typed item inputs, a complete bounded history, active option,
and unknown-lifecycle refusal prevent a substituted projection from
authorizing creation. The former isolated native fixture is now an actual
mounted REST regression: a valid local Order exists but the selected Order
owner cannot find it, so create refuses without writing a local fulfillment.

707 distinct scoped Rust successes (392 Commerce unit, 3 paid-label,
51 selected transport, 91 GraphQL parity, 120 Fulfillment unit,
13 provider-journal, 22 shipment-stock, 15 portable). The new mounted
test initially omitted the caller Idempotency-Key; corrected fixture passed
targeted retry. Two ignored; the same previously reproduced Order GraphQL
ship/deliver conflict. 53 source mutation cases and create/lifecycle,
reconciliation error, provider SPI, shipment and architecture/table guards
passed. Existing stale typed-status source markers for native Fulfillment
remain separately tracked. CodeGraph confirms deleted symbols have no
definition and selected manual create is called by REST/GraphQL; public
owner error handling is traced to both native and consumer callers.
No declaration count change: 71 owners, 44 ports, 95 public, 12 owner-root.
Remaining work: remove unused host registry fields and explicit native
test composition factories; move the actual shared native shipment
participant boundary without bringing ORM/runtime into portable ports.
The manual create preflight can still reject exact replay of a fully
allocated order before the owner sees its retained receipt; address this
through an owner-observed receipt boundary, not a new compatibility
executor or a weaker allocation/preflight rule.

## Remove superseded one-shot checkout executor

On base `c94551431e`, the old unjournaled `CheckoutService` implementation
and the unused `JournaledCheckoutService` wrapper and exports are removed.
Only shared `CheckoutError` / `CheckoutResult` definitions remain in
`services/checkout.rs`. All serving transports still enter the same
`RecoveringStagedCheckoutService` via the storefront staged runtime; embedded
integration fixtures compose that same planner, pipeline, atomic Cart handle
and Inventory/Order/Payment/Fulfillment capabilities, never a second executor.
The remaining plan-builder/detached runtime constructors cannot infer a
Fulfillment shipping reader from their local DB. The bounded shipment-history
proof now lives in its defining portable Fulfillment package and return callers
preserve their public refusal mapping. Direct one-shot native Fulfillment
creation is gone; the provider/native facade and other explicit native factory
residuals still keep the root declaration. No new contract/package edges.
The canonical first-attempt atomic Cart lifecycle refusal is terminal without
compensating a Cart lock the operation did not acquire; other failures retain
the existing retry/compensation/reconciliation disposition. Tests distinguish
a durable completed receipt from inconsistent subsequent Cart state, actual
stock reservation from catalog mutation, and a legitimate backorder from
attempting allocation in a hidden channel's location.

Verification: 573 distinct scoped Rust successes (396 Commerce unit, all
35 migrated Checkout scenarios, 51 selected/withdrawn owner/transport
cases, 91 GraphQL parity); two ignored and the same pre-existing Order
ship/deliver conflict. The final unit/Checkout repeat was green after removing
the dead one-shot error discriminant. 97 source mutation cases, staged
checkout, shipping/return, fulfillment requirement, inventory quantity,
architecture/table and strict Fulfillment layout checks passed. Full
CodeGraph synchronization remained blocked by the running index process;
source and callers confirm no old executor construction/export anywhere in
the Rust checkout. Existing separate evidence drift (Inventory invocation
trace and Inventory admin native adapter DB marker) remains unpromoted.
The prior pre-removal packet had 719 successes; do not add overlapping
results. PostgreSQL/upgraded-profile/restart evidence remains separate.

## Commerce → Fulfillment embedded return refund shipment history

On base `5b338eb585`, the explicit embedded post-order refund workflow
no longer constructs FulfillmentService or reads its unbounded native
shipment list. It requires an explicitly supplied `FulfillmentReadPort`
before creating a fresh return; exchange and claim do not need that
capability. Mounted and embedded refunds share the same bounded shipment
history validator, with exact tenant/order and non-repeated complete
parent/item identities and quantity checks before refund execution. Order
and Payment native compatibility paths are unchanged. The existing shipment
item bound and manual provider identifier now have their defining
constants in Fulfillment ports; native paths re-export the same values.
The explicit SQLite return regression refuses withdrawal without creating
a return and succeeds using the same key with the selected native adapter.
No declaration count change; legacy one-shot checkout, provider facade and
native compatibility factories still retain the Fulfillment root.
613 scoped Rust cases passed (397 Commerce unit, 51 reader/transport,
eight Order returns, 120 Fulfillment owner, 22 shipment-stock, 15 portable),
two ignored, zero failures in this scoped packet. 34 shipment-stock source
mutation cases and selected return source, architecture/table, strict FBA
and portability checks passed. Existing stale return error-context and
GraphQL compatibility source markers remain separate. The previous Order
GraphQL ship/deliver conflict was not rerun in this packet.
CodeGraph traced the original embedded reader and shared mounted caller
before edits. After concurrent integration of `a50e732822` and
`c94551431e`, the index had unresolved references and another process
held its lock; the new callers were confirmed through source and the
scoped tests, not a complete graph sync. The concurrent merge did not
change Commerce, Fulfillment or rustok-api source relative to the
integration commit. Locked metadata now also includes mandatory Core
Backup: 71 module owners, 44 ports packages, 95 public and 12 owner-root
pairs; the reviewed table was synchronized to that new graph.

## Commerce → Fulfillment selected paid-order label recovery

On base `5b338eb585`, paid-order event dispatch and the bounded recovery sweep
use one host-selected `PaidOrderLabelRecoveryPort`, not Fulfillment journal or
provider registry construction. The portable queue projections preserve native
identity and keyset order. The consumer validates the complete scoped queue/page
before dispatch, verifies exact returned tenant/order/fulfillment, and does not
publish peer-controlled provider error text. The sweep retains tenant-grouped
Order paid admission; native owner rechecks immutable operation/parent scope,
retained key and remaining budget before the original journal/receipt command.
The host publishes the selected optional Arc in activated module extensions;
withdrawal or absent owner disables both event and sweep, and an unrelated
admin create writer cannot grant a native recovery queue. The cross-tenant scan
is a trusted host-worker capability, not a tenant/remote API. Legacy native
provider façade, one-shot checkout, post-order and other explicit factories
still retain the Fulfillment root. No declaration count change. 718 distinct
scoped Rust cases passed (397 Commerce unit, three paid-label boundary, 51
owner failure, 91 GraphQL parity, 120 Fulfillment owner, 13 provider journal,
six provider SPI, 22 shipment-stock and 15 portable); two ignored and the
previously reproduced Order ship/deliver conflict. 48 source mutation cases,
SPI/architecture/table/remediation and strict FBA checks passed. Production
server compilation passed; host selection/worker election regression authored
but not run in the cold server test profile. CodeGraph synced 13 changed files
and confirmed the production coordinator as the only non-test native recovery
factory caller, with consumer queue validation in the worker and owner adapter.

## Commerce → Fulfillment selected public checkout execution

On base `5b338eb585`, the durable checkout ensure/adopt and exact recovery
trait/DTOs now have one defining portable owner package, with a one-authority
registration binding. The host alone selects the optional execution provider;
explicit withdrawal or excluded owner cannot revive a stale bare binding.
Mounted/raw GraphQL, HTTP and native storefront pass that selection into the
staged pipeline and completed-checkout recovery; the explicit JournaledCheckout
composition must supply the public Arc. Missing execution refuses before fresh
checkout effects, even for an empty-set plan whose recovery requires proof of
absence. Native stored identity, operation anchor and owner transaction are
unchanged. The consumer checks returned exact scoped parent/item data and
lifecycle before Order settlement or checkout checkpoint. A malformed selected
reply parks the existing operation for reconciliation rather than initiating
compensation from an unproven result. Legacy one-shot CheckoutService and
provider registry/journal/native facade remain foreign root residuals; no
declaration count change. 732 distinct scoped Rust cases passed (396 Commerce
unit, three paid-label boundary, 35 checkout, 51 owner failure, 91 GraphQL
parity, 120 Fulfillment owner, 22 shipment-stock and 14 portable), two ignored
and the already reproduced Order ship/deliver conflict. HTTP refuses fresh
and completed empty-set checkout when this provider is withheld; the physical
GraphQL checkout uses the chosen delegate, one ensure with the retained key
and read under the same operation identity. 13 source mutation cases, selected
owner-stage/error/lifecycle/identity and declaration/remediation/FBA gates
passed. Older Fulfillment pre-atomic-ensure source marker guards remain stale
(the retired markers are absent at base). Server production library check
passed; real-host selection regression authored but not run. Its separate
dev-profile compile check was stopped during cold dependency checking
(to avoid a redundant long rebuild); production compilation is verified.
CodeGraph synced 22 changed files and confirmed the host selector at schema,
HTTP and native storefront composition, the GraphQL mutation and both
selected execution response validation call sites.

## Commerce → Fulfillment selected lifecycle/create/recovery command contracts

On base `5b338eb585`, lifecycle and manual-create command ports,
request and input DTOs, provider resolution/result, registration bindings
and shared command runtimes now live in `rustok-fulfillment-ports`.
Root re-exports preserve one Rust type identity and wire/validation
shape; the native provider registry, owner SQL, state transition,
operation receipt/journal and borrowed stock transaction remain owner
implementation. The host selects the optional public lifecycle and
create/recovery command ports independently. Explicit withdrawal or
excluded owner fails closed; existing explicit registration/binding
and legacy combined runtime are supported, but native defaults are
constructed only at host composition from the selected Order and
Inventory shipment participant and the selected carrier registry.
The default is not cached across host/stock authorities. Mounted HTTP,
mounted and detached GraphQL consume the selected ports, and the raw
manual-create path now uses the same selected Order/read/create owner
or refuses absence, instead of native compatibility construction.
The Order shipment projection still wraps commands with selected
Fulfillment/Order read/write owners. The legacy orchestration facade
default is closed; explicit native shipment-stock fixture composition
remains available. Caller-owned lifecycle idempotency keys, retained
label-recovery key, provider operation scope, CAS and exact receipt
behavior are preserved. Remaining provider SPI, checkout execution and
explicit native legacy/orchestration factories still retain Fulfillment
root; no declaration count change.

Verification: 741 distinct scoped Rust cases passed, including 22 native
shipment-stock cases after restoring the canonical durable Outbox clock
in the SQLite fixture, and independent lifecycle/create selection across
mounted/detached GraphQL and HTTP. Four cases ignored; the previously
recorded Order ship/deliver parity conflict remains. 59 source mutation
cases plus focused command, architecture, FBA layout and table guards
passed; the portable package has no native/ORM imports. The initial
compiler incremental ICE was isolated to regenerable Commerce caches.
Selected server production library compilation passed; the real-host
independent lifecycle/create regression is authored, not executed.
CodeGraph synced 40 changed files and confirmed the HTTP/GraphQL selectors
and manual-create mutation caller. The older provider-error source verifier
still expects obsolete payment/fulfillment native mappers (payment markers
already absent on the base); it is not counted as passing.
Full workspace/PG/deployed verification separate.

## Commerce → Fulfillment selected shipping-option catalog and commands

On base `5b338eb585`, hosting selects the existing public
`Option<ShippingOptionReadBinding>` (storefront/admin as one pair) and
`Option<Arc<dyn ShippingOptionAdminCommandPort>>` separately. The native
read and command defaults are composed only by the host when Fulfillment
is selected and no explicit binding exists. Withheld or disabled readers
and writers fail closed without invoking stale bare or cached bindings.
Explicit registered server authorities retain their existing inheritance;
host-local optional withdrawal never rewrites that registration.
Cart composition propagates the selected read pair and preserves the
independently selected Region/Tax capabilities. It does not derive write
authority from reads. HTTP, mounted/raw GraphQL, Cart selected-option
validation and pre-write response enrichment now resolve the selected
pair explicitly, not a task-local or concrete owner fallback. The legacy
enrichment adapter also receives a public reader and maps its typed error
to the original stable public envelope. Both transports use the selected
public writer; its existing registered writer grant/admission/tenant/
target/active validation moves to the defining ports package, with the
root API re-exporting the same type identity. No SQL, receipt payload,
translation revision, stable Idempotency-Key, owner transaction or GraphQL
per-invocation identity semantics change. Native owner tests retain the
explicit registration test path; the portable validation tests move with
their defining code. Other Fulfillment lifecycle write/checkout/provider
runtime dependencies remain, so declaration counts are unchanged.

Verification: 745 distinct scoped Rust successes (394 Commerce unit,
35 checkout, 50 mounted/raw/HTTP owner failure, 91 GraphQL parity,
43 Order/Inventory reservation, 120 Fulfillment owner, 3 native
shipping-option idempotency and 9 portable), four ignored and one
previously reproduced Order ship/deliver state conflict. The new real
cross-transport read/write selection regression passes and was repeated
after removing the unused database lookups. Ten shipping-option
transport/context/command/diagnostic source verifiers, architecture/table/
remediation and strict Fulfillment FBA pass; a stale native Cart Region
source marker remains unrelated (absent at the recorded base).
Locked portable graph excludes ORM and owner engine. CodeGraph synced
36 changed files (including the moved validation adapter) and resolved
actual consumers: five selected-host read callers, seven GraphQL/context
read callers, three selected-host writer callers and the four command
resolver calls. Selected server production library check passed
(`cargo check --locked --offline -j 1 -p rustok-server
--no-default-features --features mod-commerce --lib`), including the
Cart host dispatcher. Real server selection regression authored, not
executed; PG/deployed acceptance separate. Next: publish and select
Fulfillment administration lifecycle/create/recovery command contracts;
continue to preserve the borrowed shipment transaction and provider
receipt admission rather than wrapping native runtime constructors.

## Commerce → Fulfillment selected lifecycle reader

On base `5b338eb585`, the existing defining
`rustok-fulfillment-ports::FulfillmentReadPort` becomes the host-selected
optional public lifecycle capability. The server alone constructs the
embedded reader when no explicit selection exists and the Fulfillment
owner is selected. A registered module reader retains its bounded
consumer-side projection validation and deadline; a trusted explicit
server registration may be inherited, but host-local withdrawal and
disabled owner never revive a stale reader. The host retains the old
Commerce runtime wrapper only as a composition carrier around its
selected public port. HTTP, mounted and directly embedded GraphQL,
Order shipment projection/cancellation and return decision reads all
consume that selection. Absent/withdrawn binding returns typed unavailable,
not a local storage query or empty fabricated projection. The private
GraphQL lifecycle facade now receives the resolver and normalized
request channel explicitly; no ambient/task-local lifecycle fallback.
Existing tenant/ID/quantity projection checks, optional not-found,
scope, public error policy and bounded diagnostic context remain intact.
Shipping-option catalog/read and write/lifecycle command runtimes still
carry other Fulfillment root edges, so no declaration counts change.

Verification: 721 distinct scoped Rust successes (394 Commerce unit,
49 mounted/raw/HTTP owner failure, 91 GraphQL parity, 8 Order
cancellation, 43 Order/Inventory reservation, 8 returns bridge,
120 Fulfillment owner and 8 portable), four ignored and one previously
reproduced Order ship/deliver state conflict. The new cross-transport
regression passes after explicitly selecting the existing effective-module
policy fixture in the raw schema; production admission was not weakened.
Actual selected and withdrawn readers return typed results, and the stale
reader receives no calls after withdrawal. Lifecycle/read-context/
diagnostic/source boundary verifiers, strict Fulfillment FBA,
architecture/table and remediation gates pass. CodeGraph sync resolved
the new selectors: host selector has three actual paths (HTTP, mounted
schema, raw context); context selector has two (private GraphQL facade
and Order/return shipment projection). The previous cancellation host
selector now also resolves four callers. Real server host selection
regression authored, not executed. Selected server production library
check passed (`cargo check --locked --offline -j 1 -p rustok-server
--no-default-features --features mod-commerce --lib`); this also compiles
the prior selected Inventory host composition. PG and deployed acceptance
remain separate.
Next: shipping-option catalog reader and administrative command
bindings, then lifecycle command/checkout/provider registry contracts.

## Selected native checkout cancellation/compensation and Inventory root removal

On reconciled base `5b338eb585`, the last Inventory owner dependency in
Commerce is replaced with the selected
`InventoryCheckoutCancellationNativePort<DatabaseTransaction>`. One native
public participant binds the Inventory-owned Product proof and Events at
host composition. HTTP, mounted/raw GraphQL and the embedded Order
compensation composition retain that selection (including withdrawal);
Commerce no longer constructs Inventory or carries its concrete Product
reference into cancellation. The tracked admission capability is checked
before Fulfillment/Payment effects for completed checkout cancellation.
A completed SKU-less checkout still requires selected residual-allocation
proof; explicit absence fails closed. Ordinary and incomplete legacy
routing and completed Order read-only replay remain unchanged. The selected
participant verifies exact Cart-versus-Order allocation identities, repairs
only verified adoption checkpoints, releases the exact batch and checks the
complete locked Order-line cohort before Commerce journal CAS/fence. Unknown
returned proof identities are refused. The physical owner SQL, locks,
deadline, original receipt mapping, compensation attempt fence, legacy SQL
writer fence and Events remain in the same borrowed Order transaction;
the owner never commits or retries it. The normal/build Commerce Cargo
graph now excludes `rustok-inventory` even transitively; explicit native
fixtures alone retain the dev-dependency. This removes one direct
owner-root pair (95 public / 12 root; 43 ports unchanged).

Verification: 858 scoped Rust successes (394 Commerce unit, 35 checkout,
48 mounted owner failure, 91 GraphQL parity, 80 Inventory integration,
8 Order cancellation, 43 Order/Inventory reservation, 8 returns bridge,
144 Inventory owner, 7 portable), five ignored and one previously reproduced
Order ship/deliver state conflict. The completed checkout test refuses
both withheld and tracked-proof-unavailable Inventory, leaving Order status,
allocation, levels, journal mappings and events unchanged; subsequent selected
cancellation succeeds. The existing mounted compensation/adoption and replay
cases pass. 86 combined source regressions, focused compensation/restock/
shipment guards, locked metadata, normal/build graphs (standard and
marketplace-financial), dependency/table/remediation checks and strict
Inventory FBA pass. The new portable contract has no runtime/ORM edges.
CodeGraph traced prior release/verification/cancellation callers; new
declarations were not yet indexed after merge, so direct reference and
Cargo inspection cover the changed source. Real host regression authored;
the initial selected server production check was interrupted by desktop
disconnection; the subsequent Fulfillment lifecycle cut completed a
selected server production library check including this composition.
The authored server host regression is not executed. Live PG/deployed
acceptance remains separate.

## Selected native shipment transaction owner

On base `6327825630`, Commerce receives the host-selected
`InventoryShipmentNativePort<DatabaseTransaction>`, one public capability
combining preparation and movement. The generic transaction trait extends
the preparation trait and the host supplies the transaction handle type.
The Inventory owner (not the Commerce adapter) binds the database, selected
Product transaction proof and Events. HTTP mounted composition, mounted
GraphQL and raw GraphQL use this capability; the orchestration and explicit
fixture helpers receive it rather than constructing Inventory. Missing or
withdrawn selection uses the existing Fulfillment closed stock port, not a
Noop; a separate preparation-only provider cannot synthesize movement.
An explicitly selected complete binding retains its identity on both the
preflight and the later prepared batch. The latter calls the same owner in
Fulfillment's borrowed transaction, with the same deadline, exact request
matching, physical/allocation locks, progress provenance and Events.
Preparation remains a rollback-only proof before carrier effects. No new
stock storage, event protocol, independent remote transaction or provider
journal is introduced. Checkout cancellation/compensation still retain the
Inventory root dependency; no declaration count change.

Verification: 823 scoped Rust successes (394 Commerce unit, 48 mounted
owner failure, 91 GraphQL parity, 80 Inventory integration, 8 Order
cancellation, 43 Order/Inventory reservation, 8 returns bridge, 144
Inventory owner and 7 portable), five ignored and the same previously
reproduced Order ship/deliver state conflict. Selected native and
preparation-only/withdrawn binding tests passed, including unchanged
stock/proof/progress before explicit successful movement. 55 source
regressions and all three relevant source guards pass, along with Inventory
strict FBA, architecture/table/remediation checks. CodeGraph traced four
selector callers (actual HTTP and GraphQL adapters included), 24 trait
impact symbols and 19 factory callers (only production host composition
plus explicit fixtures). The selected real host regression is authored,
not executed; a concurrent Forum/Admin build prevents a separate server
compile without competing for RAM. Live PG/deployed acceptance separate.
Next: checkout cancellation/compensation, with exact saved allocations,
receipt mapping and caller-owned rollback, then remove Inventory root
from Commerce normal/build metadata.

## Selected return-restock owner

Commerce's durable return completion and recovery consume the optional
`InventoryReturnRestockPort` from the host, not the concrete Inventory
runtime or Product transaction reference. Mounted HTTP/GraphQL and detached
GraphQL select the same capability; explicit absence supersedes bare bindings.
The native factory is only called by host composition (or an explicit test
fixture) with selected Inventory/Product authority and Events; it shares the
existing native shipment ledger, not an independent deployment stock owner.
Fresh tracked admission uses the selected port's
`supports_tracked_restock` before refund, order-change and completion effects.
SKU-less selected goods still require a port; empty/no-goods plans do not.
When an owner return is already completed but the Commerce journal has not
completed, recovery invokes the same selected port and exact saved return-item
identities before the journal checkpoint, irrespective of fresh admission.
Completed Commerce journal replay remains read-only. Both a missing binding
and unsupported tracked admission produce typed unavailable rather than
fabricating untracked/zero stock. The persisted receipt, tx, idempotency,
allocation, events and response validation are unchanged. Native shipment
and checkout cancellation/compensation remain root dependencies. No
declaration count changes.

Verification: 814 scoped Rust successes (393 Commerce unit, 48 mounted
owner failure, 91 GraphQL parity, 80 Inventory integration, 43 Order/Inventory
reservation, 8 returns bridge, 144 Inventory owner and 7 portable), five
ignored and the same previously reproduced Order ship/deliver state conflict.
The selected-binding test and the focused fresh/recovery admission regression
passed. Both source boundary verifiers, 47 source cases, strict Inventory
layout, dependency/table/remediation checks passed. CodeGraph traced the
existing owner constructor and both actual transports; new declarations
are indexed, but unresolved graph references leave caller edges incomplete,
so current source references were checked directly. Selected real host
test authored, not executed: the selected server `cargo check --tests`
was interrupted before completion while two concurrent Forum builds and
the CodeGraph resolver occupied almost all RAM. Full server/PG/deployed
acceptance remains separate. Next: selected shipment preparation and
borrowed Fulfillment-transaction movement together, then checkout
cancellation/compensation; retain actual native locks and Events in both.

## Selected Inventory checkout pair

The host binds the Inventory-owned `InventoryCheckoutPorts` pair directly,
rather than passing a concrete owner runtime into Commerce. HTTP, GraphQL and
staged checkout select both availability and durable identity reservations
from the same composition binding; explicit absence or excluded Inventory or
Product does not synthesize a local checkout owner. Independent selected
availability is read-only and never creates a reservation binding. Public
location metadata visibility now comes directly from the Inventory ports package.
The compensation shim retains its error-safe adapter around the same portable identity port. Existing Order/checkout journals, receipt
and adoption semantics are unchanged. The remaining direct Inventory root
imports at that checkpoint were the explicitly native transaction and
restock/shipment adapters; the subsequent restock cut is recorded above.
This is a sub-operation cut, not an owner-root inventory reduction. Scoped
tests passed 797 distinct cases after targeted fixture reruns: 392 Commerce
unit, 35 checkout, 48 owner-failure cases, 91 GraphQL parity (one pre-existing
Order state conflict remains), 80 Inventory integration, 144 Inventory unit,
and 7 portable cases. Three pre-existing cases were ignored. The initial
compilation exposed the error-safe compensation shim: its local
`rustok_inventory` alias must continue to map the portable port errors rather
than bypass the wrapper. No actual compensation owner-root edge was present
in that import. The former metadata fixture now matches the manifest
(Tenant/Customer are not required package dependencies), foreign-tenant
fixtures use distinct deterministic slugs, and shipping-profile rejection
asserts the existing static safe error messages and typed codes. Those six
stale fixture cases pass in the scoped reruns; the known Order lifecycle
ship/deliver conflict remains outside this Inventory checkout cut. The
isolated portable suite passed 7/7. Strict Inventory FBA, architecture,
table and selected availability/quantity guards passed. The exact selected
server host test is authored but its cold build was interrupted; live
PostgreSQL and deployment are not verified. The old storefront line-item error-safety guard (retired test-only resolver markers) and Inventory finite quantity error-mapping guard already fail at the recorded HEAD; isolated baseline source checks reproduced those same findings. They are not promoted to green by this cut.

## Region consumer verification (2026-11-05)

Region mappings are private to their owner. Shared Commerce fixtures apply the
Region migration chain, and Pricing's Region fixture creates a real record
through `RegionService`. The native Cart tax-policy boundary and its retained
SQLite/PostgreSQL evidence are tracked in the
[Region plan](../../rustok-region/docs/implementation-plan.md#scaffold-reference-candidate)
and [Cart verification record](../../rustok-cart/docs/implementation-plan.md#native-region-policy-verification-2026-11-05).

On local `main` based at `f465936127921b0f57b2165afead3456c409a7ff`,
`cargo test -p rustok-commerce --locked --offline --test pricing_service_test --no-run`
compiled the production library but rejected the older test target. It imports
private `rustok_pricing::entities` and has three Product constructors without
the required `brands` field. Normalize those tests against the Pricing/Product
owner APIs before claiming their Region fixture execution. Keep entities
private and retain the tests' behavioral assertions. No Commerce or platform
readiness is promoted by this continuation.

`cargo test -p rustok-commerce --locked --offline --test context_service_test`
passed all five tests with the shared fixture applying Region migrations. The
test previously expected generic validation for a missing explicit Region.
It now checks the canonical `RegionReadPort` error through
`StoreContextError::RegionBoundary` with code `region.not_found` and verifies
the same outcome for a foreign Region. Country/currency validation and locale
policy assertions remain covered. Production error mapping is unchanged.

The Cart remediation gate passed its all-target Clippy check. The changed
Commerce test passed formatting and the remediation diff/architecture checks
with `--skip-cargo`; only the targeted context tests were run for this crate.
Commerce all-target Clippy was not run. Its existing unused and deprecated
Brand API warnings remain, and the Pricing test target is still blocked as
described above. Workspace suites, mounted client parity, and long E2E remain
CI/maintainer verification.

## Product downstream continuation (2026-10-30)

Ordinary Product step-8 work on `arena/71cd6d1f-rustok`, based on
`16cb22206ca19de8218f47a1056d946105c7b09f`; no audit cursor is activated.
This bounded source slice is written, not compiled or runtime-certified. The maintainer
runs tests; step 8 as a whole is still in progress. Existing readiness labels below are not
promoted or evidence for this continuation.

### Targeted Pricing review (2026-10-30)

The maintainer asked to inspect the selected Product -> Pricing handoff before further feature
work. This is a targeted source review on the same branch/base, not a full audit or a readiness
promotion. The previous formatter/arity/marker results did **not** establish compilation:

| Finding in the live path                                                                                                                                         | Source correction                                                                                                                                                                                                                    |
| ---------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Native decrement passed `Option<String>` to the string locale constructor                                                                                        | Admit the actual caller locale, then use saved Cart locale or that caller through the shared adapter; malformed saved locale refuses                                                                                                 |
| Mounted GraphQL repricer called the aliased Pricing factory with 2 arguments after the signature became 3                                                        | Supply the resolver-scoped full selected Product runtime; include aliases in source call-shape checks                                                                                                                                |
| REST/GraphQL/runtime repricers mixed saved Cart selectors with page channel, and several did not correlate the returned quote                                    | All 8 migrated existing-line quote sites (repricing/quantity edits) use `read_storefront_cart_line_quote`; saved ID-only/global scope clears page slug, and UUID/parent/quantity/currency/region/channel correlation precedes writes |
| Staged Pricing reconstructed a synthetic service/correlation and `en` locale instead of retaining the caller                                                     | Capture the admitted Cart `PortContext`, retain real request correlation/claims and its key/deadline; saved-first locale/region still follow Cart owner policy; reject tenant/Cart mismatches before price IO                        |
| Owner `retryable: false` became `true` in Checkout/GraphQL/mounted adapters; a transient Cart-pricing boundary also became non-retryable at final staged mapping | Retain the exact owner bit and static messages; keep the final typed staged Cart-pricing retry branch                                                                                                                                |

The shared adapter delegates to the supplied Pricing port; it neither selects another provider
nor performs price selection/math, authorizes Cart access, reserves money/stock, changes quantity
tiers, or supplies a write/CAS receipt. Only two now-unused duplicated request builders were
removed after tracing their Rust consumers. No historical migration or persisted state changed.

The source also corrects imprecise lock documentation: Pricing observations happen **before**
the Cart write lock; Cart validates/applies the plan under that lock. Recovery uses existing
locked snapshots rather than fresh quotes. This is not a cross-owner transaction guarantee.

Added regression **sources, unrun**: 7 shared quote/error-admission cases, 4 staged context/error
cases, and 3 GraphQL/mounted retry-envelope cases (14 Rust cases); the guard companion adds
4 cases (13 total). Prior Product/Pricing fixtures remain unrun. Final scoped static results
are recorded here; Cargo/rustc are absent.

Executed source checks for this review (not tests or Rust compilation):

- Scalar rust-fmt 0.3.0: syntax/format/idempotence for 12 review-touched Rust files;
  this cannot check Rust types, imports, feature combinations or lifetimes.
- Node syntax and Prettier 3.7.4: 8 touched MJS files, including the **unexecuted** regression
  companion. No `node --test` or Rust test command was run.
- Tree-sitter targeted dependency/call-shape scan: 120 calls, including the previously missed
  `contextual_pricing_read_port` alias and the 4-argument staged resolver constructor;
  0 arity mismatches. This is not name/type/feature resolution or whole-crate correctness proof.
- All 20 original guard entrypoints in [Selected-identity source checks](#selected-identity-source-checks-2026-10-30)
  plus the following 4 read-only mounted/HTTP-path guards exited 0 (24/24):

  ```bash
  node scripts/verify/verify-commerce-graphql-reprice-typed-error.mjs
  node scripts/verify/verify-commerce-storefront-checkout-runtime-error-safety.mjs
  node scripts/verify/verify-commerce-storefront-staged-checkout-cutover.mjs
  node scripts/verify/verify-commerce-storefront-cart-http-error-safety.mjs
  ```

- 47/47 local file-link targets in 8 review-touched documents resolve; general anchors were
  not checked. The new review heading was checked explicitly. `git diff --check` passes;
  tracked historical migrations remain unchanged. No schema/data operation was performed.

Initial guard failures were stale checks endorsing the two-argument alias, the optional-locale
constructor, a formatting-dependent missing-variant call and no-execution documentation.
The HTTP guard also still described the replaced pre-workflow Cart-add path; it now checks
actual guarded owner composition and shared quote admission. Guards were corrected against
actual call/admission/refusal paths and truthful static-only results, not by executing regressions or treating token presence as compilation.

Remaining limits include unexecuted Rust/SQL/concurrency/mounted/remote behavior, Cart quantity/
aggregate-tier/CAS and Inventory effects, and remote SKU writes. At this review's handoff the
shared HTTP body still contained only `code`/`message`; that specific gap is addressed by the
separate canonical HTTP continuation below. Native server-function adapters retain their existing
static envelopes. Neither source slice certifies end-to-end mounted transport behavior.

### Canonical HTTP retry advice (2026-10-30)

Ordinary bounded continuation after the targeted review, on the same branch/base; no audit or
readiness state is advanced. The owner remains `rustok-web`, not a Commerce/Pricing-local DTO.

- `HttpError` / `ErrorBody` now carry optional exact owner advice. `Some(false)` is serialized,
  unknown is omitted, and a present null or non-boolean fails canonical DTO deserialization.
  Neither 503/504/409 nor existing public message wording determines that bit.
- 32 forwarding points in 31 function scopes retain existing typed-owner or final runtime policy:
  the shared port mapper, direct Commerce/Media port mappers, nested post-order OwnerPort,
  staged storefront checkout, and the already-classified paid/reversal recovery branches.
  Helpers without an explicit owner decision stay unknown; no new domain retry policy is invented.
- Existing status/code/static-message/redaction mappings are unchanged. The host delegates the
  same `HttpError` response. OpenAPI registers the DTO at module/host composition and 45 existing
  storefront Product/Cart/checkout error declarations reference its optional non-nullable member.
- The existing Next Admin registry REST helper (one status read plus eight commands) consumes
  `shared/api/http.ts`. It keeps status/code/public copy and exact advice, distinguishes absent
  from invalid evidence, admits 16 KiB within a two-second metadata budget, and does not await
  failed/stalled cancellation. Raw HTML/nested diagnostics never become fallback public text.
  It does not issue another request, create a new key, infer outcome, or authorize replay.
- Current Next buyer Product/Pricing/Cart calls use the host GraphQL executor; Leptos uses
  existing native/GraphQL adapters. This HTTP slice does not invent buyer REST clients or change
  those wire contracts. GraphQL error extensions and native envelopes remain separate transport
  projections, not evidence that a flat REST response carried metadata before this change.

Added regression **sources, unrun**: 5 canonical HTTP unit functions (including all seven kinds
with both owner bits), 2 host-delegation functions, 1 host-composed OpenAPI function and
11 Next HTTP reader functions. Coverage
includes false on 503, true on 409, unknown, malformed/null wire values, schema optionality,
body size/UTF-8/deadline and cancellation, unchanged sanitization and ignored outcome/key claims.
The existing `verify-api-surface-contract.mjs` source gate pins the completed forwarding/client
slice. No Rust compilation, OpenAPI generation, test suite, mounted/native/browser/remote IO,
SQL or concurrency proof is implied. Product step 8, quantity/tier/CAS/Inventory and downstream
Order/Fulfillment/outbox/index gates remain open; no historical migration or persisted data changed.

Executed scoped static evidence for this HTTP continuation (not tests):

- All 24 read-only source entrypoints from the targeted Pricing review were rerun, plus the
  extended API-surface gate: **25/25 exited 0**. No regression companion/test runner was invoked.
- Scalar rust-fmt 0.3.0 and Tree-sitter parse the **25 changed Rust files**; formatting is
  idempotent. This is not Rust compilation, feature/import/lifetime resolution or Cargo fmt.
- A repository source inventory finds **33 typed PortError -> HttpError functions**: each either
  forwards the bit directly or delegates to the shared mapper. All **31 changed mapper scopes**
  retain their pre-change policy ASTs after excluding the exact metadata decorators and
  formatting-only parentheses/commas/redundant expression blocks; **32 forwarding points** are
  pinned. Broad remaining retry mentions were inspected as success-report fields, delegation,
  GraphQL projections or tests, not silently assumed to be additional HTTP retry decisions.
- TypeScript 6.0.3 strictly type-checks the isolated new HTTP reader; the other two changed TS
  entrypoints parse, and their **9 existing REST calls** remain. This is not an application build.
  Node syntax checks cover the two MJS files, not execution of the eleven regression functions.
- Prettier 3.7.4 checks all **5 touched TS/MJS files**. Admin formatting uses the existing app
  options without its unavailable Tailwind plugin; these files contain no class-sorting surface.
- **94/94 local file-link targets in 12 changed documents** resolve; general anchors were not
  checked, while the new HTTP contract and handoff headings were checked explicitly. Three
  TOML files parse. Lock comparison only adds approved, already-resolved `serde_json`/`utoipa`
  dependencies to `rustok-web`; no package version changes or Cargo resolution is claimed.
- `git diff --check` passes, the branch/base remain unchanged, and no tracked historical
  migration changed. All **8 new Rust / 11 MJS regression functions remain unrun**. Cargo/rustc
  are unavailable; generated OpenAPI, mounted/browser/native/remote IO and concurrency remain
  unverified. No runtime/readiness gate or Product step-8 completion is asserted.

### Completed checkout cancellation through Inventory (2026-12-18)

The mounted Commerce/Order admin cancellation now delegates stock release for verified completed
checkout to embedded Inventory on PostgreSQL and SQLite. The additive trigger fence is keyed to
its persisted checkout checkpoint and preserves legacy and incomplete checkout release.
[The cancellation ADR](../../../../DECISIONS/2026-10-21-order-cancellation-orchestration.md)
records transaction, rollback and deployment semantics. This does not switch a remote Inventory
provider or complete any broader Commerce phase.

### Inventory-owned reservation adoption (2026-10-31)

Ordinary bounded step-8 continuation on `arena/71cd6d1f-rustok`, base
`16cb22206ca19de8218f47a1056d946105c7b09f` (observed local main
`920c0e3f5c4bfb6698caedfbc683684f4c51fa0c`). No audit ledger or integration is advanced.
The [Inventory owner contract](../../rustok-inventory/CRATE_API.md#reservation-adoption-into-order-2026-10-31-source-continuation)
and [ADR 10h](../../../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md#10h-inventory-owned-reservation-adoption-into-order-2026-10-31)
define the new boundary. This is source implementation, not runtime certification.

**Concrete cutover.** The previous Commerce adoption service read and mutated Inventory
`inventory_items`/`reservation_items` while updating its own mapping in one native transaction.
No accepted native transaction-sharing exception covered this adoption. It now calls the existing
identity port's bounded batch command; only Inventory validates/locks/mutates its reservations.
The actual order-stage constructor passes the **same supplied Inventory capability** to reserve
and order creation/adoption; order creation and adoption constructors require it explicitly.
There is no silently constructed embedded Inventory provider or single-row fallback.

**Preserved lineage and allocation.** Frozen Order inputs/responses already carry
`checkout.cart_line_item_id`; Order and fulfillment continue using these UUIDs, not array positions
or fresh Product/Pricing reads. Saved reservation/external/Variant/quantity/location and source/target
line IDs must match the complete owner response. Current Cart source, known previously adopted
source and explicitly marked lossy compaction are distinguished without rewriting historical state.
Commerce's immutable journal remains authoritative for Cart/operation identity. Custom orders with
no variant-backed reservations make no Inventory call; every actual batch is nonempty and bounded.

**Distinct transactions and recovery.** Inventory validates the whole batch and reserved-level
coverage under deterministic tenant-proved item/reservation/level locks before binding writes.
Exact already-adopted rows do not rewrite metadata/timestamps. Original exact release identity
survives; quantities, levels, external IDs and allocation location do not change. Commerce checks
all response identities before its own full-source compare-and-set journal update, then checkpoints
`order_created` separately. Lost replies, local journal/checkpoint failures and deadline expiry are
not a distributed rollback or proof of a no-effect failure.
The owner checks the full prepared metadata against the physical 32 KiB limit for the whole batch
before any write, preserving payloads and returning a nonretryable capacity refusal instead of a
deterministic generic-DB retry loop. PostgreSQL JSONB/SQLite byte representations are measured
natively in one bounded projection; this SQL remains unexecuted here. Missing/zero deadlines are
rejected before provider polling (zero `timeout` alone is not sufficient).

**Advice is not outcome.** Sanitized owner code (bounded to the journal's 100-character envelope)
and exact retry advice survive creation, pipeline, staged/journal/recovery wrappers and final staged
storefront projection. Owner/transport retryable failures retain the original operation/Order/
reservation IDs. A false hint on an unverified handoff uses the journal's existing
`reconciliation_required` state, not automatic compensation, cancellation, stock release or key
rotation. The new journal entry point reuses the canonical lease fence, settling admission, and
transactional existing parked/admission events. Private owner/journal causes are retained internally
but are not copied into public messages or the new staged boundary log.
Local pre-call journal/provenance failures can follow an earlier committed attempt, so they retain
the same bounded recovery classification; they do not authorize compensation. Recovering checkout
preserves the original typed adoption failure before the compensation lookup can erase it after a
successful park. Owner codes remain journal/bounded diagnostic facts; buyer projections retain the
existing public unavailable/reconciliation codes and static messages, not an owner receipt.

**Contract closure only.** Inventory/Commerce FBA registries now declare the existing live identity
capability and all three commands; six Inventory cases remain runtime-pending. An existing Cart
registry/static-matrix drift from the prior quantity/context slices is synchronized in both
directions: no locked-observation/context assertions are dropped and no execution status is raised.
No buyer DTO, API route, new lifecycle status, schema, applied migration, receipt, provider,
reservation outbox publisher or stock hold is introduced. Existing REST/GraphQL/native callers that
select the staged runtime keep their outer error/command contracts; no broader transport cutover
or mounted parity is implied.

#### Inventory adoption source evidence

Read-only source command:
`node scripts/verify/verify-commerce-checkout-inventory-adoption.mjs`.
Executed source-only evidence (2026-10-31; **not tests or Rust/SQL/runtime certification**):

- **11/11 read-only contract guards pass:** this adoption guard, checkout completion cutover,
  execution admission, operation events, Inventory owner/local/port diagnostic guards, both
  ecommerce FBA registry/evidence guards, and the preceding Cart priced-write/context atomicity
  guards. The new guard follows 17 sources and the actual wrapper/selected-provider/error path.
- **16/16 Rust files** pass Scalar 0.3.0 syntax/format and idempotence with edition/style edition
  2024, plus independent Tree-sitter 0.25.2 / Rust grammar 0.24.0 parsing. No types, macro expansion,
  lifetimes or feature combinations are proven. Rust constructors' separate source guard passes
  across **6150 files**.
- A source inventory over **6223 Rust files**, narrowed to 12 matching files, checks **26 targeted
  calls / 11 DTO constructors / three canonical field declarations**, with no call-arity, missing,
  extra or duplicate DTO-field findings. This is source shape, not compiler evidence.
- Both MJS files pass Node syntax-only and Prettier 3.7.4 checks (explicit formatter defaults;
  no unavailable repository Tailwind plugin). Companion imports/exports and location were reviewed
  without importing/executing its tests. Eight touched registry/evidence JSON files parse.
- **346/346 local file-link targets across 15 documents** resolve; **17 new heading links**
  resolve. Older general anchors were not exhaustively checked. `git diff --check` passes.
  The historical Inventory migration files remain unchanged; no manifest/dependency is added.
- **34 new Rust / 16 new MJS regression definitions remain unrun**, with no removed Rust test
  functions relative to the slice's before-images. The new persistence child is registered under
  `inventory_service_test`; the recovery child remains in registered `checkout_service_test`.
  Sources cover admission (all four public paths), ledger/provenance/replay/terminal markers, exact metadata byte
  boundaries/UTF-8/no truncation, selected provider/context/deadline, full reply correlation,
  bounded wrapper advice, journal fencing/events and conservative compensation disposition.

Canonical broader gates were attempted, not bypassed or called passed: architecture dependency
verification cannot find Cargo; remediation rejects quoted source-marker prose in the preceding
Cart plan; canonical docs still reports **44 errors** (ADR registry/topology/older missing targets).
These do not become green by the scoped checks, and no audit ledger/readiness status is advanced.

Maintainer-run targets: Inventory library, Commerce library, registered
`inventory_service_test` and `checkout_service_test`, plus
`scripts/verify/verify-commerce-checkout-inventory-adoption.test.mjs`. No regression test is executed
by this continuation. Cargo/rustc are absent; real rollback/contention/lost-response recovery,
installed-state migration histories, remote/mounted execution, auth/revocation fences and complete
shipment/cancellation/return/event/outbox/Index convergence remain explicit gates. Step 8 stays open.

### Atomic Cart context adoption (2026-10-31)

Continuation of the same bounded Product step-8 work; no audit cursor, readiness label, branch
or historical migration is changed. The [Cart owner contract](../../rustok-cart/CRATE_API.md#atomic-context-and-pricing-adoption-2026-10-31-source-continuation)
and [owner record](../../rustok-cart/docs/implementation-plan.md#atomic-context-pricing-adoption-2026-10-31)
own transaction/admission semantics.

Actual context writers were traced before replacement: REST patch, GraphQL context mutation and
native shipping each committed context before a separate repricer. They now build the normalized
hypothetical target, validate shipping in saved Cart Channel scope, prepare selected owner prices
and issue **one neutral Cart command** carrying the original pre-projection observation. Native
payment preparation also reuses that command builder; its formerly shared native repricer's last
live caller was migrated before removing the duplicate snapshot/adjustment builder.

The bounded preparer groups by expected Product parent and per-line quantity, deduplicates SKU
UUIDs within each group, chunks at 256 and correlates ordered response coverage/parent/SKU/context
and explicit price presence. One inherited wait budget covers all price groups; missing/unsupported
batch functionality never falls back to single reads, stored prices or another provider. Original
caller principal/claims/correlation/deadline and original Cart guard survive target projection.

Country selection/null is no longer replaced by the region's first country; explicit region/country
membership is checked. Missing shipping group patch remains missing instead of overriding scalar
null with old values. One Cart interpreter handles projection and persistence, including canonical
resolved-group overlap refusal. Native shipping requires admitted request/principal agreement and
saved Channel resolution; it does not invent a request or borrow a page slug.

Direct availability-only checkout recovers completed/checking-out carts before context handling,
skips already-current materialized context and uses explicit Preserve only without unit-price-basis
change. Pure context validation refusal stays checkout Validation, not an opaque stage failure. Snapshot preparation delegates atomic owner prepare; frozen adapter writes refuse. Existing
Some-price-plan checkout remains available. This is Cart-local atomicity, not a price/stock hold,
distributed transaction, monotonic revision, replay receipt or new automatic mutation identity.

GraphQL price preparation keeps the established `CART_REPRICE_FAILED` envelope and exact owner retry
bit. Source guards follow the new call boundary/shared adopter rather than requiring two writes.
An adjacent real compatibility diagnostic Debug leaked typed cause text; its consuming diagnostic
projection is now redacted. Retired unquoted quantity assertions are replaced with live shared
workflow checks, not restored compatibility code.

**20 new Rust / 8 new MJS regression functions remain unrun.** Source guard:
`node scripts/verify/verify-cart-context-pricing-atomicity.mjs`. Cargo/rustc are absent; tests,
compilation/types/lifetimes/features, real DB locking/rollback/contention, generated transports,
native/browser/auth/cookie transitions and remote/provider execution remain maintainer gates.
The canonical remediation gate was attempted and still rejects quoted inclusion markers in
pre-existing source checks/documentation; the architecture guard separately cannot find Cargo.
Neither is bypassed or called passed. Step 8, durable Cart mutation/outbox effects and downstream
Order/Fulfillment/Inventory/Index convergence remain open. The [final source-only checks](../../rustok-cart/docs/implementation-plan.md#executed-scoped-context-source-evidence)
record 44 scoped guards, syntax/format and call/constructor inventory, not runtime proof.

### Cart quantity adoption (2026-10-30)

The [Cart owner contract](../../rustok-cart/CRATE_API.md#priced-mutation-adoption-2026-10-30-source-continuation)
and [owner plan](../../rustok-cart/docs/implementation-plan.md#priced-quantity-adoption-2026-10-30)
own this ordinary source continuation. No audit/readiness state is advanced.

- Public Cart add previously lost the pricing guard at `OwnerCartPort`; that actual provider now
  forwards it. Root/module factories share one admitted storefront implementation.
- Priced add, quantity change and batch adoption compare original tenant/Cart/saved scope and
  line identity/quantity/money/fulfillment inputs under the existing Cart lock. New/prior line
  amounts use canonical fixed-point bounds. Pricing/Inventory IO remains before the lock.
- Bulk updates carry quoted quantity and reject duplicate/unknown/stale entries before any write.
  Unquoted storefront quantity writes and their old validator callers are retired, not retained
  as a fallback. Missing SKU identity refuses rather than scaling saved money.
- One shared workflow now backs REST/GraphQL/native quantity changes. It validates the same selected
  Product/publication/fulfillment/parent and Pricing quote, then calls Inventory for checked target
  replacement + same-SKU sibling demand. It never uses aggregate stock quantity as a price tier.
- Full priced observations admit at most 1024 lines; new priced insertion at capacity refuses.
  Explicit target-only removal can reduce oversized/corrupt-price historical carts and cannot
  authorize price adoption. Native decrement-to-remove retains its original quantity observation.
- Native reads/writes use guarded ports, shared request context/claims and one public-safe owner
  error mapper; obsolete native money/error helpers are removed after tracing their callers.
  Public endpoint/input/cart DTO shapes are unchanged; native technical error text now uses the
  same static inspect-before-retry envelope as the existing buyer adapter.
- Both Marketplace Cart snapshot mutations now acquire the same Cart row lock before
  reading/inserting/rebinding snapshots; a parallel writer cannot split Cart line money from its
  marketplace projection while a priced adoption is in flight. Read-only snapshot reads stay reads.
- Cart FBA registry/static matrices/invocation descriptors reflect seven storefront operations
  and the actual owner provider source. No artifact is upgraded to runtime evidence.

Added **14 Rust / 12 MJS regression functions**, all **unrun**. Tests are maintainer-run.
Compilation, lifetime/name/feature resolution, SQL/locking/concurrency, mounted/browser/native/
remote execution remain unverified. This is not a monotonic whole-Cart revision, price/stock
hold, authorization token or durable command receipt. Context update then repricing is still a
separate-operation boundary; unknown-outcome replay, Cart outbox/receipt publication and the
remaining downstream Order/Fulfillment/stock/Index effects remain open. No stored SKU/line/
price/stock/history or historical migration is transformed or deleted.

Executed source-only verification for this continuation:

- 29 changed Rust files parse/format/idempotently round-trip through Scalar 0.3.0 and Tree-sitter;
  14 MJS files pass Node syntax, 15 MJS/JSON files pass Prettier 3.7.4. Original style is retained
  in four other large guards to avoid cosmetic churn.
- 29 scoped read-only source entrypoints and 9 additional shared public-surface consumer gates
  pass (38 unique entrypoints). The broader FBA metadata gate now uses the existing canonical
  root-export checker: valid inline public facades are accepted without reopening Inventory's
  implementation. All ten direct checker consumers pass; three new helper regressions are unrun.
  The FBA policy-simulation runner is source-updated/syntax-checked but deliberately not executed.
- 6219 Rust sources / 27 targeted calls / 26 request/update constructors
  (including `vec!` bodies) have zero scoped arity/required-field errors; retired executable
  unquoted quantity symbols are absent. This is not type/name/feature resolution.
- 102/102 local file-link targets in 14 changed docs resolve; general anchors are unchecked and
  new dated headings are checked separately. Diff whitespace, branch/base and historical tracked
  migrations remain unchanged. All 14 Rust / 12 MJS regression functions remain unrun.

The [Cart owner evidence](../../rustok-cart/docs/implementation-plan.md#formal-blockers-reported-not-bypassed)
records Cargo/architecture unavailability and the attempted remediation gate's rejection of
pre-existing JS `include!` marker strings in the cumulative diff. Neither blocker is suppressed
or mislabeled as passed. No generated schema, mounted/native/browser/remote/SQL/concurrency,
receipt or downstream event/outbox completion is claimed; Product step 8 remains open.

### Source changes

- `services/checkout_catalog.rs` admits at most 1024 lines for **new checkout processing**,
  validates Cart/line identity and currency, and totals positive quantities by stable Variant
  UUID with checked i32 addition. A SKU with contradictory known parents refuses. This is
  not a historical Cart storage limit: no persisted line, snapshot or journal is rewritten.
- Both direct and staged preflight use that demand and exact selected Product/tenant/SKU,
  publication, channel, physical/digital and effective shipping-profile checks. Inventory is
  queried once per distinct SKU for its combined demand, and the response UUID/quantity is
  checked. Original line IDs, quantity-tier prices, labels, SKU text and metadata stay separate.
- Cart/checkout quote admission correlates SKU/parent, quantity, currency, region, saved channel
  and no explicit Price List handoff. Legitimate automatic-list sources and global fallback
  price rows remain valid; their source scope is not the request context. Cart add now reads
  Inventory for the combined existing + new demand of the exact SKU in the canonical quote
  channel, correlates the response and caps waiting at two seconds. Product's descriptive global
  quantity/`in_stock` is not admission authority; backorders stay entirely with Inventory. Price
  tiers still apply to each new line, not an invented aggregate-money quantity. REST, GraphQL
  and native composition provide the mandatory Inventory port explicitly (currently in-process,
  as staged checkout); a selected remote Inventory runtime is not certified by this wiring.
- `ChannelReadPort::read_selected_channel` completes explicit saved ID/slug selectors through
  the Channel owner. No selectors means global, never page/default context; malformed, missing,
  inactive, foreign, contradictory or unavailable selectors refuse. Commerce waits at most two
  seconds for that read; this is not proof of database-query cancellation. The resulting slug
  controls preflight/shipping visibility and each request's new reservation allocations.
- Inventory new identity allocation probes at most 4096+1 candidate SKU levels and refuses
  overflow; only active tenant-owned channel-visible locations remain candidates, including
  for backorders. Exact existing receipts precede current eligibility; release uses the original
  location. Only new reservations receive owner-controlled `allocated_channel_slug` metadata.
  Journaled Reserved rows are not reselected or repriced; a nil new location reply refuses.
- Nil guest actor IDs delegate as the Commerce service, never as fabricated User identities.
  This supplies call identity, not customer/guest authorization. Inventory's public root and
  `ports` paths now use the same admitted wrapper; the raw persistence implementation is private.
  Touched Inventory entry logs retain bounded request facts, not caller payloads.

### Mounted catalog and selected Pricing read/write continuation (2026-12-23)

REST and GraphQL receive explicit optional Product catalog, structural proof,
legacy HTTP list, filtered list, stock-hydrated detail, command/schema/Media
capabilities. Mounted state no longer holds Product read runtime. Existing
Cart quantity, context and payment preparation now select host Pricing and
Inventory availability instead of recreating owners; the original observation
guard, exact SKU/parent/quantity/currency/channel correlation and single guarded
Cart write remain. Empty context updates may proceed without a Pricing reader;
new SKU quotes fail closed without one. Pricing query/preview/write paths
select read and write independently from host composition (no local fallback
when an explicit provider lacks its other capability). Only a truly detached
schema retains the compatibility baseline.

### Selected Product identity -> Pricing continuation (source only)

Pricing read/write factories and Cart repricing retain the selected Product identity/native
proof capabilities. The checkout plan itself needs only `ProductCatalogReadPort`; the three
mounted transports now supply one selected optional read port to `StorefrontCheckoutRuntime`
and share `complete_storefront_checkout_input`. Pricing separately receives its selected
`PricingReadPort` (which retains its own identity admission). This removes duplicate runtime
parameters and prevents an accidental second Product selection. Missing Product or Inventory
blocks fresh checkout but permits exact authorized completed receipt replay. Native
Product/Cart/Pricing and Order/Payment/Fulfillment preparation retain host selection.

Pricing validates exact tenant/SKU/optional parent and response order before money IO; bounded
inspection pages use the same selected catalog/identity owner. Missing or failed capability is
an explicit refusal, never local substitution or an unpriced SKU. Native admin preview uses
actual authenticated request context and canonical tenant-aware admission. Price List refusal
no longer becomes missing Product; public retryability does not promote unsupported capabilities
to retry loops. External SKU authoring/legacy preview refuses until a real write protocol replaces
local Variant locking. One Pricing engine, stable UUIDs and persisted journals remain unchanged.

The old direct native Cart decrement PricingService construction is migrated too. It now uses
the selected Product runtime/canonical read factory, actual caller metadata and saved Cart
locale/channel pair without page fallback. Missing/mismatched request context and malformed
saved quantity/channel refuse. Broader quantity CAS, aggregate tier semantics and stock/effect
convergence remain future verification/implementation, not a claim from this routing correction.
Public inspection validates stored money with Pricing's existing quote row validator; link
correlation retains Product's any-locale lookup rather than inventing a stricter locale resolver.

Focused Rust regressions and the new source-guard companion are **not executed**. The positive
external-identity fixture intentionally creates Pricing tables but no Product tables; this is
regression source, not evidence that a real remote adapter/database works. All real remote,
compilation, persistence, cancellation and mounted gates remain open.

### Selected-identity source checks (2026-10-30)

- Scalar `@scalar/rust-fmt` 0.3.0 WASM parsed/formatted 35 selected Rust sources with
  edition/styleEdition 2024; a second format pass was identical. This is not compilation.
- Prettier 3.7.4 and `node --check` cover eight touched MJS files, including the new companion
  **without importing/executing its tests**. Rust and Node regression suites are unrun.
- A tree-sitter source inventory found no arity mismatches in 75 relevant calls to the changed
  factories/SDK/completion APIs. This is not Rust name, lifetime, trait or type resolution.
- Four SSR-only Product dependency/feature declarations and their existing Cargo.lock entries
  are structurally consistent. Cargo is unavailable; dependency resolution, compilation and
  the Cargo-metadata architecture guard remain unproven/blocked, not passing.
- The following **20 read-only source guard entrypoints exited 0** after constructor/operation
  markers were updated to the actual selected-runtime, shared batch and eight-read contract:

```bash
node scripts/verify/verify-commerce-checkout-plan-product-projection-context.mjs
node scripts/verify/verify-commerce-checkout-plan-inventory-context.mjs
node scripts/verify/verify-commerce-checkout-plan-marketplace-snapshot-context.mjs
node scripts/verify/verify-commerce-fulfillment-requirement-boundary.mjs
node scripts/verify/verify-inventory-reservation-owner-context.mjs
node scripts/verify/verify-inventory-reservation-local-context.mjs
node scripts/verify/verify-inventory-port-diagnostic-safety.mjs
node scripts/verify/verify-pricing-storefront-boundary.mjs
node scripts/verify/verify-product-storefront-boundary.mjs
node scripts/verify/verify-cart-storefront-boundary.mjs
node scripts/verify/verify-cart-storefront-native-client-error-safety.mjs
node scripts/verify/verify-commerce-graphql-cart-pricing-context.mjs
node scripts/verify/verify-pricing-read-local-context.mjs
node scripts/verify/verify-pricing-write-local-context.mjs
node scripts/verify/verify-pricing-product-identity-context.mjs
node scripts/verify/verify-pricing-owner-port-error-safety.mjs
node scripts/verify/verify-pricing-admin-boundary.mjs
node scripts/verify/verify-commerce-graphql-query-pricing-error-safety.mjs
node scripts/verify/verify-commerce-graphql-pricing-owner-diagnostic-safety.mjs
node scripts/verify/verify-commerce-graphql-pricing-error-safety.mjs
```

`git diff --check` passes; tracked historical migration modifications remain empty. File targets
of 290 relative links in 11 touched owner/verification/ADR documents resolved at this handoff;
anchors were not checked. These observations do not certify SQL, remote adapters, cancellation,
concurrency, auth policy, mounted requests, browser rendering, deployment or FFA/FBA readiness.
No test, Rust compile, database or mounted execution is claimed, and step 8 stays in progress.

### Live identity and persisted-state inventory

| Owner/path   | Persisted identity or observation                                                | Preservation / limit                                                                           |
| ------------ | -------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- |
| Product      | Product UUID, stable Variant UUID, sparse axis assignments and revision/receipts | No tuple/text/position fallback; no SKU deletion in this slice                                 |
| Pricing      | `prices.variant_id`, context/tier provenance; quote observations                 | One Pricing engine; displayed/catalog money is not authority                                   |
| Cart         | `cart_line_items.id`, `product_id`, `variant_id`, money/fulfillment snapshots    | Demand aggregation does not merge or recatalog stored lines                                    |
| Checkout     | prepared Cart hash, immutable order plan, reservation journal IDs/external keys  | Existing checkpoints preserve original request, locale, lines and recovery identities          |
| Inventory    | inventory-item Variant UUID, level/location UUID, reservation identity           | New-only scoped selection; exact replay/release never relocate an old receipt                  |
| Order        | order line UUID/Variant UUID and frozen money/labels                             | Order plan copies separate lines; no current-catalog rewrite of history                        |
| Fulfillment  | Order-line/reservation linkage and allocated stock location                      | No text-derived SKU mapping; shipment/cancellation/return effects still need full verification |
| Index/events | Product revision/refresh and inventory/pricing invalidation consumers            | No retirement justified by names; event/outbox and mounted convergence evidence remains open   |

### Regression source and verification boundary

Unexecuted Rust regression sources cover checked SKU grouping/admission, exact sparse SKU
membership and fulfillment, aggregate preflight against stock 4/5, incorrect owner replies,
quote context/provenance, scoped Cart admission/overflow/owner failure/timeout, canonical
Inventory backorders, saved Channel pairs, visible/hidden stock,
archived-location receipt replay and exact repeated release, and public Inventory entry wiring.
The persistence cases are included by the explicitly registered `inventory_service_test` target
(`autotests = false`); the new file alone is not an executable target.

The projection-context source guard reads the real shared helper and both call paths rather
than obsolete inline markers. Its fixture regressions are added but not executed. Current
commands and the source/runtime distinction are listed in
[verification](../../../../docs/verification/README.md#product-downstream-sku-contracts).
The Cart storefront SSR Inventory dependency and local lock entry are synchronized manually,
not resolved by Cargo. Completed scoped checks on 2026-10-30:

- Scalar parses and idempotently formats 26 selected Rust sources (not native rustfmt,
  macro expansion, type checking or compilation).
- Eight edited MJS files pass syntax checks; test modules are not imported/executed.
- Twelve selected read-only source-guard entrypoints pass, including shared checkout/Cart
  SKU demand, fulfillment propagation, Inventory entry diagnostics, Product/Cart/Pricing
  storefront boundaries and all eight contextual GraphQL Pricing read operations.
- The Cart SSR Inventory dependency/local lock entry passes structural TOML checks only;
  `git diff --check` passes and tracked historical migrations have no diff.
- The architecture dependency guard is **blocked**: its `cargo metadata` subprocess cannot
  start because Cargo is absent. This is not a passing architecture result.

No tests, Rust compilation, database/concurrency, mounted/native/GraphQL/browser, deadline
cancellation, deployment or CI evidence is claimed. Selected documentation file links are
checked separately from their anchors; this is not a full documentation/readiness audit.

### Remaining step-8 work (not closed by this slice)

- Pricing receives the selected Product identity port. The Product gRPC adapter and host
  now wire that port. Selected-provider parity and mounted tenant/auth/channel/locale
  behavior still need end-to-end evidence.
  Missing capability refuses. SKU price authoring remains embedded-only until remote write
  coordination/CAS/receipts replace local Product Variant locking; do not retire identity state
  based only on source wiring or introduce a second resolver.
- Trace Cart quantity mutations/tier repricing, Order lineage and the complete reservation-to-
  fulfillment/shipment/cancellation/return chain under the selected runtimes and auth/tenant/
  channel/locale context. Current source correlation is not end-to-end execution evidence.
- Verify inventory/pricing events, transactional outbox, Index invalidation and cancellation/
  recovery concurrency. Identity allocation updates stock and its receipt transactionally but
  this slice adds no reservation outbox publication; downstream convergence is not certified.
- Preserve historical migrations and installed data. Step 9 may retire only consumer-traced,
  proven-unused code/state; no Product/SKU/price/stock/Cart/Order history is removed here.

Last reviewed: 2026-09-25

## FFA/FBA status

- FFA status: `in_progress`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`
- Checkout orchestration consumer contract: `commerce.checkout_orchestration` in `crates/modules/rustok-commerce/contracts/commerce-fba-registry.json`.
- Provider registries:
  - `crates/modules/rustok-payment/contracts/payment-fba-registry.json`
  - `crates/modules/rustok-fulfillment/contracts/fulfillment-fba-registry.json`
  - `crates/modules/rustok-order/contracts/order-fba-registry.json`
  - `crates/modules/rustok-pricing/contracts/pricing-fba-registry.json`
  - `crates/modules/rustok-inventory/contracts/inventory-fba-registry.json`
  - `crates/modules/rustok-product/contracts/product-fba-registry.json`
  - `crates/modules/rustok-customer/contracts/customer-fba-registry.json`
  - `crates/modules/rustok-cart/contracts/cart-fba-registry.json`

## Audit 2026-09-25: mounted owner-runtime composition

- [x] Require host-composed `CommercePaymentReadRuntime` and `CommercePaymentCommandRuntime` for mounted Commerce GraphQL schema composition. The mandatory Payment capability now fails closed instead of silently synthesizing an in-process wrapper when host composition is incomplete.
- [x] Compose the Commerce Payment GraphQL wrapper runtimes in `apps/server::attach_commerce_provider_registries`, preserving host/server-selected owner runtimes and deterministic in-process construction only at the explicit host-composition boundary.
- [x] Remove obsolete duplicate admin REST implementations for order changes and returns. Each route now has one canonical transport adapter: owner-port reads/commands or the dedicated Commerce orchestration boundary.
- [x] Extend `verify-commerce-fulfillment-requirement-boundary.mjs` with the Payment runtime-composition guard.
- [ ] Execute the Commerce/server Rust test suites and the static verifier against a repository checkout; this environment cannot run the repository build because the GitHub source is not mounted locally.

## Audit 2026-09-25: Tax port error-envelope hardening## Audit 2026-09-25: Tax validation detail hardening## Audit 2026-09-25: Admin shared HTTP error-envelope hardening## Audit 2026-09-25: Order owner port diagnostic hardening## Audit 2026-09-25: Mounted Admin Order Detail owner-port cutover## Audit 2026-09-25: Mounted Store Product runtime capability integrity## Audit 2026-09-25: Store shared HTTP error-envelope hardening

- [x] Replace StoreContext validation/currency public messages with stable envelopes; internal
      `StoreContextError` details are no longer exposed by the mounted shared HTTP mapper.
- [x] Remove full StoreContextError, Customer PortError, tenant/user identities, and channel
      identifiers/slugs from shared storefront diagnostics; retain only bounded shape/kind facts.
- [x] Update `verify-commerce-storefront-shared-http-error-safety.mjs` to require the bounded
      diagnostic contract and explicitly forbid the removed raw payload patterns.
- [ ] Continue the mounted Store/Admin non-PortError envelope audit across remaining controllers.

- [x] Mount the Product owner list and detail handlers in
      `crates/modules/rustok-commerce/src/controllers/store/products.rs`. Both share a
      request context builder and a typed HTTP error mapper.
- [x] Route list reads through `CommerceHttpRuntime::product_storefront_http_read_port()`.
      Source verifiers require that accessor, the owner query and a single storefront list handler.
- [ ] Continue the mounted Commerce route audit for any remaining foreign owner construction.

- [x] Replace the mounted `show_order` PaymentService/FulfillmentService direct constructions
      with the existing `PaymentOrderReadPort` and `FulfillmentReadPort` capabilities from
      `CommerceHttpRuntime`, preserving the existing optional payment/fulfillment read semantics.
- [x] Remove the now-orphaned domain-level order-detail PaymentError/FulfillmentError
      mappers and their diagnostic facts rather than retaining a divergent second mapping path.
- [x] Extend `verify-commerce-admin-order-detail-fulfillment-error-safety.mjs` to require
      owner read-port handoffs and forbid direct foreign owner construction and obsolete mappers.
- [ ] Audit the remaining mounted Commerce controllers for direct foreign owner service
      construction and migrate each live path to its canonical owner capability.

- [x] Remove complete `DbErr`/`OrderError` debug payloads and raw tenant/transition/validation
      values from checkout-identity and checkout-completion owner-port diagnostics.
- [x] Centralize Order owner diagnostic facts into bounded context/error-shape helpers covering
      validation text length, resource UUID shape, transition field lengths, and opaque causes.
- [x] Extend the broad ecommerce public-port verifier and canonical fixture regression coverage
      to require the bounded Order diagnostics and reject the former raw patterns.
- [ ] Continue the same audit for remaining non-PortError envelopes and compatibility adapters.

- [x] Remove generic Debug-based raw error logging from the shared Commerce admin HTTP
      envelope helper; it now records only stable owner/error-kind/public-code/status facts.
- [x] Remove the remaining full PortError debug payload from post-order owner-port error
      handling in the same shared admin module.
- [x] Update the existing admin order/fulfillment HTTP safety verifier so this shared
      helper is required to remain bounded and raw Debug logging is explicitly forbidden.
- [ ] Continue the broader non-PortError public-envelope audit across mounted REST/GraphQL
      and client transport adapters.

- [x] Make the Tax request-validation helper accept only static public detail, eliminating
      accidental future `Display`/formatted-input leakage through `PortError::Validation`.
- [x] Replace the duplicate-country-rule message that previously embedded the submitted
      country code with a stable public message and add a verifier regression guard.
- [ ] Continue owner-level mapper review for remaining Tax/Promotion and non-`PortError`
      public envelopes, then collect the maintainer-owned execution evidence.

- [x] Stop the legacy TaxCalculationPort implementation from copying arbitrary
      TaxError::Validation text into public PortError messages; validation now uses a
      stable tax calculation envelope.
- [x] Remove full PortError debug payloads from the canonical in-process tax adapter
      diagnostics while retaining bounded error-kind/code/message-length facts.
- [x] Extend the ecommerce public-port safety verifier and fixture regression coverage
      to protect the TaxCalculationPort and canonical tax diagnostic boundary.
- [ ] Continue the broader mapper cleanup for promotion and remaining non-PortError
      public envelopes, plus compile/runtime evidence for all new source guards.

## Audit 2026-09-25: Fulfillment lifecycle status typing

- [x] Replace raw string comparisons in the Fulfillment admin command owner adapter with
      FulfillmentStatusKind accessors, including ship admission, reship replay/transition,
      and cancel replay/transition.
- [x] Replace the remaining Commerce fulfillment orchestration/facade lifecycle filters
      with the Fulfillment-owned typed status view.
- [x] Extend verify-ecommerce-typed-lifecycle-statuses.mjs to assert these Fulfillment
      surfaces and reject their former raw lifecycle comparisons.
- [ ] Continue the broader typed-status cutover for remaining critical checkout,
      compensation, order, payment, fulfillment, and durable journal state-machine paths.

## Audit 2026-09-25: correlation-safe Cart Checkout diagnostics

- [x] Replace raw Cart Checkout owner-boundary diagnostics with bounded correlation/context
      facts and typed error-shape metadata; validation, database, tenant-context, local-owner,
      and service-owner logs no longer emit tenant IDs, actor values, transport context,
      PortError debug payloads, or arbitrary validation text.
- [x] Extend the broad ecommerce public-port verifier with isolated Cart Checkout mapper
      sections and source guards so the bounded diagnostic contract cannot regress.
- [ ] Keep the broader correlation-safe mapper cleanup open for payment execution/
      compensation, fulfillment, inventory, customer, tax, promotion, remaining ecommerce
      adapters, and non-PortError public envelopes.

## Audit 2026-09-25: source-integrity blockers

- [x] Repair the malformed `CommerceGraphqlRuntimeData` initializer so every composed owner runtime is separated correctly and the GraphQL runtime source remains compilable.
- [x] Repair the malformed marker array in `verify-order-post-order-command-port.mjs` so the post-order owner-boundary guard is valid JavaScript.
- [x] Bound the PostgreSQL legacy fulfillment-index backfill and validation casts so malformed or oversized legacy metadata fails closed instead of being evaluated as an unsafe integer cast during migration.
- [x] Restore checkout identity metadata on `fulfillment_items` during the typed-identity migration rollback for PostgreSQL, SQLite, and MySQL, preserving clean/upgraded/down/reapply symmetry.
- [x] Sanitize Commerce GraphQL checkout validation envelopes so `CommerceError` and owner `PortError` diagnostics cannot leak raw validation text to clients; add a static guard for both paths.
- [x] Sanitize the legacy GraphQL cart shipping-option helper so owner `PortError` messages cannot bypass the checkout public error envelope.
- [x] Make the shared `legacy_graphql_error` mapper always use its caller-owned public message instead of copying an arbitrary `async_graphql::Error` message into the client envelope; existing cart helper verification now passes its source contract again.
- [ ] Run the Rust compiler and static verification suite after this repair; runtime, migration, and test evidence remains maintainer-owned for this continuation.

## Payment workstream

- Payment storefront and webhook boundary is guarded by `scripts/verify/verify-payment-storefront-boundary.mjs`.
- Durable webhook event ingress relies on signature-verified provider result identities instead of untrusted transport headers.
- Refund creation identity and refund `creation_key` are guarded by `scripts/verify/verify-payment-refund-identity.mjs`.
- Provider outcome lifecycle and error taxonomy are guarded by `scripts/verify/verify-payment-provider-outcome-contract.mjs`.
- Stripe payment provider runtime attachment is guarded by `scripts/verify/verify-payment-stripe-runtime.mjs`.
- Commerce storefront transport handoff and native adapter `storefront/src/transport/native_server_adapter.rs` are guarded by `scripts/verify/verify-commerce-storefront-transport-handoff.mjs`.
- [x] Update the legacy GraphQL runtime parity refund mutation helper to pass explicit idempotency keys.

## Source of truth

This file is the only human-maintained source of truth for ecommerce execution
order, completion marks, verification state, and promotion gates.

Rules:

- `[x]` means source or retained execution evidence exists in `main` or in the
  implementation branch that updates this plan.
- `[ ]` means implementation or required evidence is still missing.
- Source implementation and runtime verification are separate tasks.
- Local owner plans and FBA registries may contain owner detail but must not
  contradict this plan.
- No FBA or FFA status is promoted from source inspection alone.
- Newly discovered work is recorded here before or with implementation.
- Legacy migrations must not invent actor, locale, provider, or financial facts.
- A broad invariant must be reopened when one production path still violates it.

`rustok-commerce` owns cross-domain ecommerce orchestration. Product, cart,
customer, region, pricing, inventory, order, payment, fulfillment, tax, promotion,
and market/store remain owner bounded contexts. Marketplace persistence belongs to
the explicit `rustok-marketplace-*` family and must never be folded into
`rustok-commerce`.

## Scope

`rustok-commerce` owns cross-domain ecommerce orchestration.

## Current state

- Ecommerce audit gate: `reopened_p0`.
- Ecommerce FFA: `in_progress`.
- Ecommerce FBA: `boundary_ready`.
- Payment FFA: `in_progress`.
- Payment FBA: `boundary_ready`.
- Marketplace family source gate: `open`.
- Marketplace family FFA: `in_progress`.
- Marketplace root FFA: `not_started`.
- Marketplace root FBA: `in_progress`.
- Marketplace seller FFA: `in_progress`.
- Marketplace seller FBA: `in_progress`.
- Marketplace listing FFA: `in_progress`.
- Marketplace listing FBA: `in_progress`.
- Marketplace financial source: `reversal_recovery_and_seller_balance_transfer_v3_source_ready_unvalidated`.
- Marketplace production gate: `closed` until compiled contracts, clean/upgraded
  migrations, tenant isolation, contention, restart, mounted transports, remote
  profiles, and financial reconciliation evidence are retained.

### Accepted fulfillment capability cutover

The static `commerce -> fulfillment` module edge and unconditional startup requirement
are removed. Commerce now supports a digital-only operating mode without shipping or
Fulfillment. Product publishes the canonical typed requirement; Cart and Order persist
the immutable line snapshot; checkout validates that snapshot against current Product
state; digital lines receive no shipping profile, delivery group, shipping charge,
fulfillment item, or fulfillment row; mixed checkout invokes Fulfillment only for the
physical subset. Existing in-flight physical work may block provider disable or require
explicit reconciliation, while historical completed state remains readable under
Fulfillment ownership.

The remaining Commerce gap is owner-port parity on non-checkout mounted/admin paths;
that is separate from the completed typed fulfillment requirement cutover.

The canonical state matrix and disable rules are in
[`docs/architecture/settings.md`](../../../../docs/architecture/settings.md). No
current FFA/FBA status implies that this cutover is already implemented.

## Milestones

### Audit 2026-07-22: reopened P0 work

The following items were rechecked against current `main` after the staged checkout,
payment webhook, marketplace allocation, commission, and ledger source waves.

- [x] Reinspect the current checkout, compensation, order port, payment boundary,
      marketplace economics checkpoint, and master implementation plan.
- [x] Confirm that `CheckoutCompletionPort` ignored `cart_id` and
      `shipping_option_id`, created and confirmed an order through separate calls, and
      returned `order.checkout_result_projection_unavailable` for recovery reads.
- [x] Confirm that staged checkout and compensation constructed foreign
      `OrderService`, `PaymentService`, and `FulfillmentService` instances directly.
- [x] Confirm that checkout order creation and compensation queried the owner-owned
      `orders` table directly through JSON metadata instead of a typed order owner port.
- [x] Confirm that multiple ecommerce port mappers still place raw database/internal
      error text into public `PortError.message`.
- [x] Confirm that checkout/order/payment/fulfillment orchestration still relies on
      string lifecycle matching in critical paths.
- [x] Confirm that the marketplace economics checkpoint migration omitted MySQL
      integrity/immutability guards and left the PostgreSQL trigger function behind on
      rollback.
- [x] Harden the checkpoint migration source with PostgreSQL/SQLite/MySQL guard
      parity, fully immutable update behavior, and explicit backend cleanup before down.
- [x] Make economics checkpoint source admission concurrency-safe: after a failed
      insert, roll back the possibly aborted transaction, adopt the committed row when
      evidence is identical, and classify different evidence as a typed conflict rather
      than exposing a backend unique-violation error.
- [x] Add focused SQLite source coverage for concurrent identical adoption and
      concurrent conflicting evidence classification.
- [ ] Execute the checkpoint concurrency tests and retain PostgreSQL/MySQL contention
      evidence in addition to the SQLite source coverage.
- [ ] Run clean/upgraded/down/reapply checkpoint migration tests on SQLite,
      PostgreSQL, and MySQL; retain evidence.
- [x] Add owner-owned `order_checkout_identities` storage and an immutable order-local
      journal with typed reads by checkout operation, order, and known source cart.
- [x] Backfill only valid checkout operation and hash facts from legacy order metadata;
      keep an unknown historical cart or missing hashes as `NULL`.
- [x] Publish `CheckoutOrderIdentityPort` with typed read, bind, and explicit
      owner-local legacy adoption operations.
- [x] Cut staged checkout order identity and compensation identity recovery over to
      the order-owner port.
- [x] Remove direct `orders` SQL, local order-identity lookup helpers, and
      `order.metadata` identity validation from commerce creation and compensation.
- [x] Implement idempotent `CheckoutCompletionPort` create/place/replay and result
      reads by checkout operation and cart.
- [x] Cut staged checkout order creation/confirmation over to the owner completion
      command and explicit owner-provided recovery projection.
- [x] Remove `OrderService` construction from the staged order stage and pipeline.
- [x] Publish `CheckoutOrderCompensationPort` and
      `CheckoutPaymentCompensationPort` as owner-local compensation boundaries.
- [x] Cut the mounted compensation service over to typed order/payment owner ports;
      the old compensation source remains unmounted compatibility source.
- [x] Keep order identity/adoption, order cancellation, payment collection mutation,
      provider journal inspection, and provider cancel execution inside owner modules.
- [x] Preserve the pre-cutover `payment_collection:{collection_id}:cancel` provider
      key and immutable request payload so upgraded retry adopts one journal row instead
      of issuing a second provider cancellation.
- [x] Publish `CheckoutPaymentExecutionPort` for collection prepare, authorize,
      capture, and recovery reads with payment-owned provider journal and lifecycle policy.
- [x] Publish `CheckoutFulfillmentExecutionPort` for typed fulfillment set
      create/adopt/read without commerce SQL over fulfillment tables.
- [x] Publish `CheckoutOrderPaymentSettlementPort` for owner-local paid transition and
      payment-reference replay validation.
- [x] Cut mounted payment and fulfillment stages plus pipeline recovery over to the
      payment, fulfillment, and order owner ports.
- [x] Preserve canonical authorize/capture provider keys and legacy immutable request
      payload values so upgraded retries adopt existing provider-operation journal rows.
- [x] Keep payment provider result checkpointing, local collection mutation,
      fulfillment persistence/recovery, and order paid transition inside owner modules.
- [x] Add focused owner-port source tests and static commerce/order identity and
      completion-cutover boundary verifiers.

- [x] Add static compensation and owner-stage guards plus versioned order/payment/
      fulfillment workflow contracts without promoting FBA/FFA status.
- [x] Execute isolated unit fixtures for the completion-cutover verifier: 3/3 pass.
- [x] Add fail-closed `PortError` sanitization for unavailable/invariant failures at
      construction and serde transport boundaries, plus static source guards.
- [x] Harden pricing read/write port mapping: technical causes are internal-only and
      logged with correlation id, tenant, owner operation, and stable error code.
- [x] Harden `PaymentCollectionPort` create/reuse/status mapping with correlation-aware
      validation, lifecycle, provider, and database logging plus stable public messages.
- [ ] Finish correlation-safe mapper cleanup for order, payment execution/compensation,
      fulfillment, inventory, customer, tax, promotion, remaining ecommerce adapters, and
      non-`PortError` public envelopes.
- [x] Publish canonical typed lifecycle views for cart, order, order change, order
      return, payment collection, payment, refund, and fulfillment while preserving
      backward-compatible string transport fields and fail-closing unknown values.
- [x] Cut checkout order payment settlement and order compensation over to
      `OrderStatusKind` with manual reconciliation for unknown or effectful states.
- [x] Cut payment checkout compensation over to `PaymentCollectionStatusKind`, including
      cancel-race adoption, captured/manual-reconciliation routing, and provider-cancel
      admission.
- [x] Cut payment owner checkout execution authorize/capture admission and replay over
      to `PaymentCollectionStatusKind`; unknown states require manual reconciliation.
- [x] Cut the mounted commerce payment stage over to typed payment collection and order
      lifecycle views for authorization, capture, replay, and order admission.
- [x] Mount fulfillment ensure/read through the root typed lifecycle factory; pending,
      shipped, and delivered states are replay-safe while cancelled and unknown states
      require manual reconciliation.
- [x] Cut order checkout recovery and mounted order projection validation over to
      `OrderStatusKind`; pending resumes through owner confirmation and unknown states fail
      closed without raw string policy matching.
- [x] Cut atomic cart admission, mounted checkout finalization, and mounted compensation
      release/result validation over to canonical cart/order/payment lifecycle views;
      unknown cart states require manual reconciliation or fail closed.
- [x] Cut payment owner core transitions, refund creation, public provider
      orchestration, normalized webhook application, and mounted fulfillment captured-state
      recovery over to canonical typed lifecycle views.
- [x] Cut mounted REST, GraphQL, native, and root storefront checkout completion over to
      one staged recovery entrypoint with explicit idempotency and host payment-provider
      registry composition.
- [x] Remove the superseded one-shot checkout service and journal wrapper, plus
      public re-exports; migrate integration scenarios to the sole staged pipeline.
      Scoped compile/replay and all 35 checkout cases passed; upgraded-path evidence
      remains separately tracked below.
- [ ] Execute order identity/completion/compensation/payment/fulfillment Rust tests and
      the full static verifier set against a repository checkout.
- [ ] Execute order identity clean/upgraded/down/reapply, tenant mismatch, contention,
      legacy adoption, completion/compensation/payment/fulfillment kill-point, restart,
      and remote-profile evidence on SQLite, PostgreSQL, and MySQL.
- [ ] Remove the temporary owner metadata adoption bridges and superseded
      creation/confirmation/compensation/pipeline source after all recovery consumers use
      typed owner identity.
- [ ] Replace remaining direct foreign owner service construction outside the mounted
      staged checkout path with typed owner ports or explicit owner-provided adapters.
- [ ] Propagate typed lifecycle statuses through owner ports and remove string status
      matching from critical checkout, compensation, order, payment, and fulfillment paths.
      The 2026-09-25 slice now covers FulfillmentAdminCommandPort plus Commerce fulfillment
      orchestration/facade lifecycle checks; remaining critical paths still require cutover.

## Audit 2026-07-27: standalone dependency and topology P0

The marketplace/ecommerce isolation audit reopened the following topology work.
These are source-contract defects, not verification-only tasks.

- [x] Confirm that ecommerce and marketplace owner crates do not depend on AI, MCP,
      Alloy, or Media orchestration.
- [x] Confirm that `rustok-commerce` currently has undeclared hard dependencies on
      marketplace allocation, commission, ledger, and root orchestration.
- [x] Confirm that Commerce migrations and `MarketplaceFinancialRuntime` require
      marketplace owners even though `CommerceModule`, `rustok-module.toml`, and the
      `mod-commerce` feature do not declare or enable them.
- [x] Make marketplace financial integration an explicit optional Commerce capability;
      base Commerce composes and migrates without any marketplace owner in source.
- [x] Align the base `rustok-module.toml` / `CommerceModule::dependencies` contract with
      marketplace-free `mod-commerce`, and align Cargo capability features,
      distribution/server composition, migration sources, listeners, GraphQL/REST/OpenAPI
      surfaces, runtime injection, and worker startup with explicit marketplace financial
      selection.
- [x] Add `scripts/verify/verify-commerce-marketplace-financial-capability.mjs` as the
      lightweight source guard for the minimal Commerce topology; it is source-reviewed
      but not executed in this slice.
- [ ] Execute the minimal/base and marketplace-financial compile/migration profiles and
      the new topology guard, then retain evidence when validation policy allows it.
- [ ] Move remaining mounted Commerce REST/GraphQL construction of Product, Order,
  Payment, and Fulfillment concrete services behind host-composed owner ports.
- [x] Route checkout-plan shipping-option reads through the typed
      `ShippingOptionReadPort`; the builder no longer constructs `FulfillmentService`
      and accepts a host-selected shipping-option read port.
- [x] Make Fulfillment optional at the Commerce module-composition boundary: root/package
      dependency declarations no longer require it, and paid-order label listeners register only
      when the Fulfillment provider capability is actually composed.
- [x] Remove the remaining direct GraphQL cart shipping validator path in favor of the
      typed Fulfillment shipping-option read port, and reject selections without a matching
      physical delivery group.- [x] Publish Product-owned `ProductCatalogCommandPort` / `ProductCatalogCommandRuntime`,
      host-compose embedded or external command providers, and cut mounted admin REST
      product create/update over to the owner port with deadline, payload-bound deterministic
      write identity, channel, actor, locale, and stable public errors.
- [x] Cut mounted admin REST Product detail over to the host-selected
      `ProductCatalogReadPort`, preserving `PRODUCTS_READ`, tenant/actor/channel context,
      requested locale plus tenant fallback locale, a bounded deadline, and stable public errors.
- [x] Publish an optional fail-closed admin-list capability on `ProductCatalogReadPort`
      without changing the existing `AdminProductListQuery` public shape, and cut mounted
      admin REST Product list to the host-selected owner port while preserving exact legacy
      status/vendor/product-type/search filtering, created-at-desc ordering, pagination,
      locale fallback, empty missing-title projection, normalized/default shipping-profile
      slug, tags, request context, deadline, and public error envelope.
- [x] Cut mounted admin GraphQL Product catalog reads to the host-selected
      `ProductCatalogReadRuntime` / `ProductCatalogReadPort`, preserving tenant/permission
      admission, typed catalog filters, pagination validation, requested/default locale,
      request channel, authenticated actor, bounded deadline, response projection, and
      correlation-aware stable public owner errors.
- [x] Publish an optional filtered storefront-list capability without changing
      `PublishedProductsRequest`, and cut mounted storefront GraphQL Product catalog reads
      to the host-selected `ProductCatalogReadRuntime` / `ProductCatalogReadPort` while
      preserving search/category/sort/attribute filters, pagination validation, channel
      visibility, requested/default locale, service actor/deadline context, response
      projection, and correlation-aware stable public owner errors.
- [x] Publish Product-owned `ProductCatalogSchemaReadPort` as an optional secondary
      capability on `ProductCatalogReadRuntime`, preserving existing catalog-read runtime
      construction, and cut mounted GraphQL `productAttributes`, `catalogCategories`, and
      `productAttributeSchemas` to it with current-tenant/permission admission,
      authenticated actor, trimmed locale, request channel, bounded deadline, and the
      shared stable Product GraphQL public error mapper.
- [x] Cut mounted GraphQL `productEffectiveForm` to the host-selected
      `ProductCatalogSchemaReadPort::read_effective_form`, preserving current-tenant and
      `PRODUCTS_READ` admission, authenticated actor, trimmed locale, request channel,
      bounded deadline, existing product/category input precedence, and the shared stable
      Product GraphQL public error mapper.
- [x] Cut mounted GraphQL `productAttributeValues` to the host-selected
      `ProductCatalogSchemaReadPort::read_product_attribute_values`, preserving current-tenant
      and `PRODUCTS_READ` admission, authenticated actor, trimmed locale, request channel,
      bounded deadline, the existing GraphQL projection, and the shared stable Product
      GraphQL public error mapper.
- [x] Cut mounted GraphQL `storefrontCatalogSearchOptions` to the host-selected
      `ProductCatalogSchemaReadPort` using its existing `list_categories` and
      `list_attributes` capabilities, preserving storefront-channel admission, required
      trimmed locale, current-tenant scope, service actor, request channel, bounded deadline,
      exact category/attribute option projection semantics, and the shared stable Product
      GraphQL public error mapper.
- [x] Publish optional fail-closed `ProductCatalogReadPort::list_legacy_admin_products`
      and cut mounted legacy admin GraphQL `product` / `products` to the host-selected
      Product read runtime, preserving current-tenant and Product permission admission,
      the detail resolver's existing storefront-channel gate, authenticated actor, request
      channel, requested/default locale fallback, bounded deadline, `NotFound -> null`,
      status/vendor/search filters, created-at-desc ordering, clamped pagination,
      `Untitled product`, normalized/default shipping-profile fallback, tags, telemetry,
      response projection, and shared stable Product GraphQL public errors.
- [x] Cut mounted legacy storefront GraphQL `storefrontProduct` / `storefrontProducts`
      to host-composed Product read capabilities while preserving storefront admission,
      current tenant, id-over-handle detail semantics, locale/channel visibility, public
      inventory, legacy filters/order/pagination, title/shipping fallback, tags, telemetry,
      and stable public errors.
- [x] Cut mounted admin REST Product delete/publish/unpublish lifecycle commands to the
      host-composed Product command runtime with required caller `Idempotency-Key`, scoped
      command identity, bounded context, unchanged permissions/responses, and stable owner
      errors.
- [x] Cut mounted GraphQL Product create/update/publish/delete lifecycle execution to
      the host-selected `ProductCatalogCommandRuntime` / `ProductCatalogCommandPort`, keep
      create/update compatibility validation and public error identities, and require an
      explicit caller `idempotencyKey` for every lifecycle execution with scoped command
      identity and no compatibility-generated caller identity.
- [x] Teach Product Admin FFA lifecycle commands to retain one GraphQL caller
      idempotency key across explicit retries, then make mounted GraphQL `idempotencyKey`
      non-null/mandatory after updating current regression callers to supply explicit keys.
- [ ] Complete Product schema-write durable idempotency: mounted consumers already use
      typed Product owner write capabilities with mandatory caller identity. Source-complete
      durable owner receipts cover all six schema create operations; update-style schema writes still need explicit owner replay semantics.
- [x] Publish the order-owned `OrderReadPort` for complete order, return, and
      order-change detail/list projections with canonical read context/deadline policy,
      stable typed errors, filters, ordering, totals, and explicit unvalidated evidence.
- [x] Host-compose `CommerceOrderReadRuntime`, require it in Commerce HTTP and GraphQL
      schema data, and cut admin REST order list/detail to the owner port while preserving
      public envelopes and payment/fulfillment detail aggregation.
- [x] Cut mounted GraphQL order list/detail to the host-selected runtime with validated
      actor, resolved channel, locale fallback, deadline, and embedded-schema fallback.
- [x] Cut storefront HTTP order detail and shared ownership reads to the host-selected
      runtime while preserving customer resolution, locale fallback, public envelopes,
      and the concrete operations after ownership validation.
- [x] Cut storefront return and order-change list reads to the same host-selected
      runtime while preserving filters, ordering, complete DTOs, totals, and envelopes.
- [x] Cut GraphQL return/order-change detail and list reads to the scoped host-selected
      runtime with validated actor, resolved channel/effective-locale context, typed
      not-found compatibility errors, and no concrete owner service storage.
- [x] Cut mounted admin return/order-change detail and list reads to the host-selected
      runtime while preserving `ORDERS_READ`, filters, clamped pagination, totals, public
      envelopes, actor/channel/effective-locale/deadline context, and unchanged mutation,
      payment, and fulfillment ownership.
- [ ] Execute compile and mounted parity for the four admin post-order GET routes.
      The superseded compatibility GET handlers are already absent from the source;
      only validation evidence remains.
- [ ] Retain compile, mounted parity, deadline/failure, restart, and remote-adapter
      evidence for order and post-order projections before status promotion.
- [ ] Correct Product's declared dependency contract or extract its direct
      inventory/pricing persistence operations behind owner ports; the current manifest
      declares only Taxonomy while production code uses Inventory and Pricing persistence.
- [ ] Make the server's AI dependency truly optional so a non-AI ecommerce deployment
      can be composed without compiling the AI host.

## FBA/FFA architecture invariants

- [x] Keep owner persistence, lifecycle policy, receipts, events, and provider policy
      inside owner modules.
- [ ] Use typed FBA ports rather than foreign entities, direct foreign service
      construction, or cross-module DB access on every production orchestration path.
- [x] Carry tenant, actor, effective locale, channel, correlation, deadline, and
      idempotency context across published owner calls.
- [x] Keep in-process providers behind the same contracts expected by remote adapters.
- [x] Build FFA as module-owned core/model/transport/i18n/thin-UI packages; hosts only
      compose them.
- [x] Require explicit native/GraphQL transport selection; silent fallback is
      forbidden unless explicitly contracted and verified.
- [x] Use `core_only -> core_transport -> core_transport_ui`.
- [x] Keep the commerce admin FFA boundary locked by
      `scripts/verify/verify-commerce-admin-boundary.mjs`; the native adapter lives at
      `admin/src/transport/native_server_adapter.rs`.
- [x] Keep root GraphQL and state-machine aliases removed so callers use explicit
      module paths rather than umbrella re-exports.
- [ ] Keep provider raw payloads, signatures, SQL errors, SDK errors, and internal
      invariant details out of owner persistence and public errors on every ecommerce port.
- [x] Preserve unknown historical attribution as typed unknown provenance rather than
      sentinel UUIDs or guessed locales.
- [x] Allow request-scoped hosts to inject typed owner ports, authorization, and
      canonical `PortContext`; FFA packages must not construct foreign providers.
- [ ] Retain compiled remote-profile evidence before FBA `transport_verified`.
- [ ] Retain mounted native/GraphQL parity before FFA `phase_b_ready`.

## Commerce orchestration

### Checkout

- [x] Require stable checkout idempotency across REST, GraphQL, native, and UI.
- [x] Route production checkout through staged recovery orchestration.
- [ ] Resolve cart, product, pricing, inventory, order, payment, and fulfillment only
      through typed owner boundaries on every production path; mounted storefront checkout
      completion is cut over, while other ecommerce orchestration paths still require
      cutover/audit.
- [x] Persist immutable plans, operation identity, hashes, lease, stages, errors, and
      owner ids.
- [x] Keep the checkout inventory reservation entity aligned with the adopted order-line
      column introduced by the checkout lifecycle migration.
- [x] Resume persisted stages and adopt already committed owner outcomes where owner
      identity is available.
- [x] Prevent a second active checkout for the same cart.
- [x] Provide durable compensation state and block provider execution during open
      reconciliation.
- [x] Persist typed marketplace cart/checkout snapshots and fail closed when marketplace
      identity or economics are missing.
- [x] Run marketplace allocation and commission assessment before payment capture.
- [x] Persist a lease-bound allocation/commission economics checkpoint and adopt it on replay.
- [x] Post marketplace ledger after capture through a durable financial operation and gate
      fulfillment on saved ledger evidence.
- [x] Add backend-parity source guards and reversible cleanup for the marketplace
      economics checkpoint migration.
- [x] Add concurrent economics-checkpoint admission/adoption and typed conflict source
      coverage without promoting runtime evidence.
- [x] Add order-owned typed checkout operation identity storage, truthful legacy
      backfill, immutable guards, and owner-local reads/journal source.
- [x] Populate, read, bind, and adopt order identity through
      `CheckoutOrderIdentityPort` from staged creation and owner-local compatibility paths.
- [x] Remove direct `orders` table reads and order metadata identity validation from
      checkout creation and compensation.
- [x] Implement one idempotent owner command for order create/place/replay and durable
      checkout-result reads by operation/cart.
- [x] Cut staged checkout creation/confirmation and payment-ready recovery over to
      `CheckoutCompletionPort` plus an explicit owner-provided full-order projection.
- [x] Preserve crash compatibility with the previous staged request hashes only inside
      the owner recovery adapter; new creation always uses the owner completion command.
- [x] Allow reservation adoption after the owner order is confirmed and retain durable
      `inventory_reserved -> order_created -> payment_ready` commerce checkpoints.
- [x] Cut checkout compensation over to `CheckoutOrderCompensationPort` and
      `CheckoutPaymentCompensationPort`.
- [x] Keep provider journal inspection and provider cancellation inside payment owner;
      preserve the canonical pre-cutover cancel identity for upgraded replay.
- [x] Keep order identity resolution, cancellation, and lifecycle replay inside order
      owner; paid/shipped/delivered states fail closed into manual reconciliation.
- [x] Cut payment prepare/authorize/capture/read over to
      `CheckoutPaymentExecutionPort`; commerce owns only stage checkpoints.
- [x] Cut fulfillment create/adopt/read over to
      `CheckoutFulfillmentExecutionPort`; commerce no longer queries fulfillment storage.
- [x] Cut order paid transition/replay over to
      `CheckoutOrderPaymentSettlementPort`.
- [x] Mount owner-port pipeline recovery so payment and fulfillment state reloads use
      the same owner stages as live execution.
- [x] Preserve canonical provider authorize/capture keys and pre-cutover request payload
      values for upgraded journal replay.
- [x] Add static guards for order identity, completion, compensation, and mounted
      payment/fulfillment/pipeline owner boundaries.
- [x] Use canonical typed order/payment collection lifecycle views in payment owner
      execution/compensation and mounted payment execution; unknown values fail closed.
- [x] Route mounted fulfillment ensure/read through
      `TypedCheckoutFulfillmentExecutionPort`; cancelled and unknown owner states require
      manual reconciliation before checkout can continue.
- [x] Use `OrderStatusKind` in the owner recovery adapter and mounted order projection
      policy; legacy pending resumes through the owner confirm command.
- [x] Use canonical `CartStatus` in atomic checkout admission, mounted finalization, and
      mounted compensation release; compensation snapshots expose typed order/payment
      status views without changing wire fields.
- [x] Use canonical payment collection/payment/refund statuses in owner core lifecycle,
      refund admission/replay, public provider orchestration, webhook application, and
      mounted fulfillment captured-state validation.
- [x] Route REST, GraphQL, native, and root storefront completion through
      `RecoveringStagedCheckoutService`; all mounted transports preserve the caller
      idempotency key and host payment-provider registry.
- [x] Remove old checkout completion and journal composition source and public
      re-exports; all 35 retained checkout integration scenarios now use the staged
      pipeline. Upgraded/restart evidence remains separate.
- [x] Replace fulfillment metadata identity with owner-owned typed persistence and a
      concurrency-safe uniqueness constraint.
- [ ] Remove temporary metadata write/adoption bridges and old executor/compensation/
      pipeline source after upgraded/restart evidence proves every recovery path uses typed
      identity.
- [ ] Retain REST/GraphQL/native staged parity plus order completion/adoption, payment
      execution, fulfillment execution, settlement, cart finalization/release, compensation,
      kill-point, restart, and PostgreSQL/MySQL contention evidence.
- [ ] Execute complete mounted operator compensation/reconciliation workflows.

### Return completion

- [x] Keep refund/exchange/claim completion orchestration in commerce.
- [x] Persist durable return-completion operation and immutable command snapshots.
- [x] Atomically admit command and pending operation before provider/owner effects.
- [x] Adopt existing refunds/order changes/completed returns and reject conflicting
      replay payloads.
- [x] Classify uncertain external outcomes as `reconciliation_required`.
- [x] Publish tenant-scoped operator list/show/retry without exposing command payloads.
- [x] Remove superseded REST/GraphQL return-completion helper paths after both
      transports moved to `ReturnCompletionOrchestrationService`.
- [x] Enforce return-completion operation SHA-256 request-hash and terminal
      stage/status invariants at the persistence layer across supported database backends.
- [ ] Apply return-completion migrations on clean/upgraded SQLite/PostgreSQL/MySQL.
- [ ] Execute replay, conflict, admission/claim contention, lease expiry, process-exit,
      restart, and reconciliation-resolution evidence.

## Marketplace Family

### Naming and composition

- [x] Use mandatory `rustok-marketplace-*` crate names and `marketplace_*` slugs.
- [x] Publish `rustok-marketplace` as a composition/orchestration root with no owner
      tables.
- [x] Publish seller, listing, allocation, commission, ledger, and payout as separate
      owner modules.
- [x] Keep Marketplace modules opt-in and outside default module/server sets.
- [x] Keep catalog, prices, stock, orders, payments, and generic orchestration in their
      existing owner modules.
- [x] Register owner migrations through the composed `MigrationSource` graph without
      cross-owner foreign keys.

### Marketplace root

- [x] Compose seller directory over `MarketplaceSellerReadPort`.
- [x] Compose listing directory and eligibility over `MarketplaceListingReadPort`.
- [x] Keep root consumers free of SeaORM, owner entities, and owner DB access.
- [x] Compose order commission posting and financial reversals over typed commission and
      ledger ports with deterministic child idempotency keys.
- [x] Advertise ledger v3 seller balance transfer capability without adding root persistence.
- [ ] Add deterministic multi-order payout orchestration over per-order ledger transfers.
- [ ] Compile/execute root consumers and retain remote timeout/degraded/fallback
      evidence.
- [ ] Keep root FFA absent until an aggregate control room can compose owner view
      models without owning policy.

### Seller FBA completed

- [x] Own seller identity, legal profile, onboarding/lifecycle, memberships, roles,
      and seller policy.
- [x] Keep platform RBAC separate from seller membership policy.
- [x] Keep base seller rows language-agnostic and localized `display_name` in
      normalized translation rows.
- [x] Enforce tenant/seller/locale identity, normalized locale tags, and
      `VARCHAR(32)` storage.
- [x] Use exact effective locale from `PortContext`; owner-side fallback is forbidden.
- [x] Return `resolved_locale` through FBA and FFA projections.
- [x] Create seller, translation, and initial owner membership atomically.
- [x] Persist durable actor-bound command receipts and reject idempotency conflicts.
- [x] Use SQL `ON CONFLICT` for concurrent translation upsert.
- [x] Route all seller FBA writes through the receipt executor.
- [x] Persist append-only seller lifecycle/moderation events with truthful command or
      legacy-snapshot provenance and bounded newest-first timeline reads.
- [x] Commit onboarding review, suspension, and reactivation state, immutable event,
      completed receipt, and normalized response snapshot in one owner transaction.
- [x] Commit seller creation, profile update, onboarding submit, member add, and member
      update state, locale-bound immutable event, completed receipt, and normalized response
      snapshot in one owner transaction.
- [x] Publish every completed live seller/member contract through the transactional
      outbox before receipt completion and transaction commit.
- [x] Prove completed-receipt replay does not append another lifecycle/member event and
      event persistence failure rolls back state plus the pending receipt.
- [x] Backfill legacy seller prose as truthful snapshot events, project current prose
      from the immutable timeline, and drop mutable compatibility columns in source.

### Seller FFA completed

- [x] Publish module-owned seller admin core/model/transport/i18n/Leptos package.
- [x] Implement native and GraphQL source workflows over the same ports/envelope.
- [x] Use canonical request effective locale and return `resolved_locale`.
- [x] Preserve idempotency key for retries and forbid implicit transport fallback.
- [x] Add bounded lifecycle/member event history models, native server transport,
      GraphQL adapter, and timeline UI over the owner read port.

### Seller remaining

- [ ] Add normalized verification facts and KYC provider SPI without raw payloads.
- [ ] Compile seller/core/GraphQL/admin packages, apply clean/upgraded PostgreSQL
      migrations, and execute locale, replay, tenant, contention, rollback, outbox,
      mounted FFA, and remote-profile evidence.

### Listing FBA completed

- [x] Own seller/master-variant/market/channel identity, seller SKU, versioned terms,
      lifecycle, approval, immutable events, and deterministic eligibility.
- [x] Keep canonical localized product copy, prices, stock, and fulfillment state in
      their owner modules.
- [x] Store no localized product copy or locale-keyed JSON maps in listing tables.
- [x] Use no cross-module DB foreign keys.
- [x] Publish typed listing read/command ports with deadline, error, and idempotency
      rules.
- [x] Resolve seller/product facts through seller and product FBA ports.
- [x] Persist durable listing command receipts and normalized result snapshots.
- [x] Persist append-only listing events with typed provenance and bounded newest-first
      timeline reads.
- [x] Route all eight listing commands through atomic owner state/terms + event +
      receipt executors.
- [x] Check completed receipt replay before provider reads for create, publish, and
      reactivate, then re-check admission after provider preflight.
- [x] Require actor/effective locale for command events.
- [x] Keep `MarketplaceListingService` read-only; direct write bypasses are removed.
- [x] Import legacy approval/suspension notes as `legacy_snapshot` events with null
      actor/locale and source-column metadata.
- [x] Remove mutable `approval_note` and `suspension_reason` from final entity, DTO,
      write paths, and post-cutover schema.
- [x] Register listing in modules, distribution, and server as opt-in backend owner.
- [x] Restore evented module registration and FBA command routing after parallel source
      drift.
- [x] Define the sealed, typed nine-event `MarketplaceListingEvent` family and preserve
      it through transactional outbox relay and Iggy transport.
- [x] Publish one external contract event from receipt completion in the same owner
      transaction as state/terms, internal event, and completed receipt.
- [x] Keep moderation notes, reasons, arbitrary metadata, and imported legacy snapshots
      out of the external contract payload and live relay path.

### Listing FFA source completed

- [x] Publish `rustok-marketplace-listing-admin` with framework-neutral models/core,
      explicit transport facade, English/Russian catalogs, and a thin Leptos adapter.
- [x] Model listing directory/detail, current terms, immutable history, and all eight
      listing commands.
- [x] Preserve the same command/idempotency key for explicit retry.
- [x] Render `legacy_snapshot` events as unknown attribution rather than command facts.
- [x] Require a request-scoped host runtime with typed listing ports, authorization,
      and canonical `PortContext` construction for native execution.
- [x] Publish listing GraphQL roots and a real GraphQL admin adapter over the same
      host-composed typed ports as authenticated native execution.
- [x] Register the module-owned admin package and locale path in the listing manifest.
- [x] Register the nested admin crate in workspace/admin hydrate and SSR feature graphs.
- [x] Add platform `marketplace_listings` permissions and module-owned workflow mapping.

### Listing remaining

- [ ] Add product matching/approval before automated EAN/GTIN matching,
      deduplication, or buy-box ranking.
- [ ] Compile listing/root/provider/admin contracts and execute clean/upgraded
      migrations, replay, provider-preflight races, locale/provenance constraints, tenant
      isolation, PostgreSQL event/outbox atomicity, contention, rollback, relay, restart,
      and mounted transport evidence.

### Marketplace order allocation and finance

- [x] Own immutable order-line allocations without duplicating customer order aggregates.
- [x] Snapshot seller, listing, commission result, fulfillment ownership, and monetary
      allocation at checkout.
- [x] Prevent one seller lifecycle operation from mutating another seller allocation.
- [x] Create versioned deterministic commission policy owner.
- [x] Create immutable double-entry ledger before balances or payouts.
- [x] Derive pending, available, reserved, paid, and negative seller balances from immutable
      seller-payable entries.
- [x] Add append-only refund/chargeback reversals with exact original-entry links and
      cumulative capacity.
- [x] Add payment-owner processed-event observers, durable reversal inbox/recovery, safe
      operator transports, and a durable historical adaptation-failure journal.
- [x] Add append-only pending release, reserve hold/release, payout settlement/reversal
      ledger transfers with exact reference-entry lineage and cumulative capacity.
- [x] Keep PSP split-payment optional; internal allocation/ledger correctness does not
      depend on a PSP.
- [x] Add payout scheduling owner and exclusive ledger-entry assignment.
- [ ] Add payout provider accounts, operation journal, verified webhook inbox, transfer
      execution, lookup recovery, and deterministic multi-order settlement orchestration.
- [ ] Add accounting/vendor surfaces and retained contention/reconciliation evidence.

## Payment workstream

- [x] Keep collections, payments, refunds, provider-operation journals, and webhook
      inbox state in payment.
- [x] Publish typed payment collection ports and idempotent refund identity.
- [x] Publish `CheckoutPaymentCompensationPort` for owner-local collection read,
      provider-journal replay, external cancel, local cancel, and safe outcome projection.
- [x] Preserve the canonical pre-port provider cancel key and immutable request payload
      so upgraded compensation retries do not duplicate the PSP call.
- [x] Publish `CheckoutPaymentExecutionPort` for owner-local collection prepare,
      authorize, capture, and recovery reads.
- [x] Preserve canonical authorize/capture keys and immutable legacy payload values so
      upgraded staged checkout retries adopt existing provider journal rows.
- [x] Checkpoint normalized provider success before local collection mutation and route
      local persistence failure after provider success to reconciliation.
- [x] Route Fulfillment local provider-result reconciliation through the owner receipt-aware lifecycle boundary so `provider_operation` metadata and journal commit remain transactionally coupled; validate replay request identity before local mutation.
- [x] Guard provider operations through the provider registry with CAS journals and
      explicit reconciliation outcomes.
- [x] Route uncertain external outcomes to reconciliation and forbid auto-reclaim.
- [x] Keep refund reservation validation in the idempotent
      `PaymentRefundCreationService` and remove the superseded `PaymentService` duplicate.
- [x] Add tenant-scoped Stripe source and deployment-owned secret resolution.
- [x] Mount verified webhook ingress and persist only normalized immutable facts.
- [x] Recover received/failed/expired events; isolate dead letters and require
      operator-only replay.
- [x] Normalize `refund.completed` and `chargeback.completed`, run host-composed observers
      only after payment owner application, and mark provider events processed only after observers
      succeed.
- [x] Keep marketplace reversal consumers free of raw provider payloads and signatures.
- [x] Use `PaymentCollectionStatusKind` in checkout execution, checkout compensation,
      and the mounted payment stage; unknown collection states require manual reconciliation
      or fail closed.
- [x] Use canonical payment/refund lifecycle policy in `PaymentService`, idempotent
      refund creation, public provider orchestration, normalized webhook application, and
      mounted fulfillment captured-state recovery.
- [x] Remove production storefront completion use of the legacy `CheckoutService`;
      mounted REST, GraphQL, native, and root completion use staged payment-owner execution.
- [x] Make `PaymentCollectionPort` error mapping correlation-aware and keep validation,
      lifecycle, provider, configuration, outcome, and storage causes out of public messages.
- [x] Remove the superseded checkout service/journal source; scoped compile/replay
      passed on the staged executor.
- [ ] Audit payment execution/compensation and remaining admin/provider adapters.
- [ ] Detect marketplace-associated reversal events that omit required typed marketplace facts
      and route them to durable operator review.
- [ ] Execute checkout compensation and payment execution provider replay, crash,
      concurrent claim, unknown-outcome, and reconciliation-required evidence.
- [ ] Execute production-like Stripe, real signature, redelivery, restart, replica,
      degraded, reconciliation, observer replay, and operator evidence.
- [ ] Prove adapters never own payment/refund lifecycle state.
- [x] Harden Marketplace Payout ledger-boundary error mapping so internal owner messages
      cannot cross the payout port boundary; preserve stable codes and classify forbidden,
      unavailable/timeout, and invariant failures as safe public categories.
- [x] Extend the ecommerce public-port static verifier to cover Marketplace Payout
      ledger-boundary redaction and exact typed error-kind preservation.
- [x] Extend the same fail-closed error-boundary treatment through Marketplace
      Commission and Marketplace Ledger: foreign owner messages are redacted at each hop and
      typed PortError kinds are preserved instead of being collapsed by retryability.
- [x] Remove direct RegionService construction from mounted staged checkout; the checkout
      plan builder now receives the RegionReadPort through the owner factory.
- [x] Move Marketplace Allocation, Commission, and Ledger checkout composition behind
      owner-provided in-process command-port factories; staged Commerce no longer constructs
      foreign marketplace services directly.

## Verification

### Verification and promotion checklist

Source inspection is not execution evidence.

### Static

Admin payment HTTP diagnostics use the host request correlation, not a
collection/refund ID disguised as a correlation value. The caller's
`Idempotency-Key` remains independent of correlation and is still required.
The standard server composition excludes Marketplace. Select
[`modules.marketplace.toml`](../../../../modules.marketplace.toml) with the
[native build procedure](../../../../docs/architecture/distribution-profiles.md#marketplace-build)
to add the Marketplace family without changing default tenant enablement.
This does not select the separate Commerce marketplace-financial capability.

- [ ] `cargo fmt --all -- --check`
- [ ] `npm run verify:ecommerce:fba`
- [ ] `npm run verify:marketplace`
- [x] `node scripts/verify/verify-marketplace-seller-events.mjs`
- [ ] `node scripts/verify/verify-marketplace-listing-event-contract.mjs`
- [ ] `node scripts/verify/verify-marketplace-listing-provenance-cutover.mjs`
- [ ] `node scripts/verify/verify-order-read-port.mjs`
- [ ] `node scripts/verify/verify-commerce-graphql-order-read-port.mjs`
- [ ] `node scripts/verify/verify-commerce-storefront-order-read-cutover.mjs`
- [ ] `node scripts/verify/verify-commerce-storefront-post-order-read-cutover.mjs`
- [ ] `node scripts/verify/verify-commerce-admin-post-order-read-cutover.mjs`
- [ ] `node scripts/verify/verify-commerce-admin-order-route-error-context.mjs`
- [ ] `node scripts/verify/verify-commerce-order-identity-boundary.mjs`
- [ ] `node --test scripts/verify/verify-commerce-order-identity-boundary.test.mjs`
- [ ] `node scripts/verify/verify-commerce-checkout-completion-cutover.mjs`
- [x] `node --test scripts/verify/verify-commerce-checkout-completion-cutover.test.mjs`
      (isolated fixture execution: 3/3 pass)
- [ ] `node scripts/verify/verify-commerce-checkout-compensation-owner-boundary.mjs`
- [ ] `node scripts/verify/verify-commerce-checkout-owner-stage-boundary.mjs`
- [ ] `node scripts/verify/verify-commerce-storefront-staged-checkout-cutover.mjs`
- [ ] `node scripts/verify/verify-ecommerce-public-port-error-safety-v2.mjs`
- [ ] `node scripts/verify/verify-commerce-marketplace-financial-capability.mjs`
- [ ] `node scripts/verify/verify-commerce-product-command-port.mjs`
- [ ] `node scripts/verify/verify-commerce-product-rest-lifecycle-command-cutover.mjs`
- [ ] `node scripts/verify/verify-commerce-product-graphql-lifecycle-command-cutover.mjs`
- [ ] `node scripts/verify/verify-product-admin-lifecycle-retry-consumer.mjs`
- [ ] `node scripts/verify/verify-commerce-product-admin-detail-read.mjs`
- [ ] `node scripts/verify/verify-commerce-product-admin-list-read.mjs`
- [ ] `node scripts/verify/verify-commerce-product-admin-graphql-read.mjs`
- [ ] `node scripts/verify/verify-commerce-product-storefront-graphql-read.mjs`
- [ ] `node scripts/verify/verify-product-catalog-schema-read-port.mjs`
- [ ] `cargo xtask module validate commerce`
- [ ] `cargo xtask module validate order`
- [ ] `cargo xtask module validate payment`
- [ ] `cargo xtask module validate fulfillment`
- [ ] `cargo xtask module validate marketplace`
- [ ] `cargo xtask module validate marketplace_seller`
- [ ] `cargo xtask module validate marketplace_listing`
- [ ] Inspect marketplace ledger v3 and seller-balance-transfer v1 source guards.
- [x] Add a static guard that forbids direct `orders` SQL, local identity lookup helpers,
      and `order.metadata` identity reads in commerce creation/compensation source.
- [x] Add a static guard that forbids old order create/confirm executors and
      `OrderService` in the staged order stage/pipeline.
- [x] Add a static guard that forbids direct order/payment services and payment provider
      journal access in the mounted compensation source.
- [x] Add a static guard that forbids `PaymentService`, `FulfillmentService`,
      `OrderService`, provider journal access, and fulfillment SQL in mounted payment,
      fulfillment, and pipeline source.
- [x] Add static guards for fail-closed public `PortError` transport sanitization and
- [x] Add a static fulfillment-requirement boundary guard spanning Product, Cart, Order, and Checkout.
      typed order/payment/fulfillment/cart lifecycle use in checkout execution, recovery,
      finalization, settlement, compensation, provider orchestration, webhook application,
      and mounted owner stages.
- [x] Add a storefront staged-cutover guard that forbids `CheckoutService` and
      `JournaledCheckoutService` construction in mounted REST, GraphQL, native, root, and
      staged completion paths.
- [x] Extend the public-error guard to pricing and `PaymentCollectionPort`, including
      correlation, tenant, operation, stable code, and raw-cause bans.
- [x] Add static source guards for host-selected complete order and post-order read
      runtime composition plus admin REST complete/post-order, mounted GraphQL
      complete/post-order, and storefront order/return/change cutovers without changing
      mutation, payment, or fulfillment ownership; unmounted admin compatibility GET
      handlers remain explicit source debt.
- [ ] Execute the new public-error, typed-lifecycle, storefront-cutover, order-read,
      marketplace-financial topology, Product command-port, Product REST lifecycle,
      Product GraphQL lifecycle, Product admin-detail read, Product admin-list read,
      Product admin-GraphQL read, Product storefront-GraphQL read, and Product
      schema-directory read static guards against a repository checkout and retain their
      output.

### Compile/tests

- [ ] `cargo check -p rustok-commerce --lib --no-default-features --features server`
- [ ] `cargo check -p rustok-commerce --lib --features marketplace-financial`
- [ ] `cargo test -p rustok-commerce --test checkout_marketplace_economics_checkpoint`
- [ ] `cargo check -p rustok-order --all-features`
- [ ] `cargo check -p rustok-server --no-default-features --features mod-commerce`
- [ ] `cargo check -p rustok-server --no-default-features --features commerce-marketplace-financial`
- [ ] Targeted `OrderReadPort` seven-operation, locale fallback, context, typed-error,
      host-composition, admin REST, mounted GraphQL, and storefront HTTP transport tests.
- [ ] `cargo test -p rustok-order --test order_checkout_identity`
- [ ] `cargo test -p rustok-order --test checkout_order_identity_port`
- [ ] `cargo test -p rustok-order --test checkout_completion_port`
- [ ] Targeted staged checkout completion/adoption/replay, compensation, and order
      payment settlement tests.
- [ ] Targeted REST/GraphQL/native staged checkout parity, idempotency conflict, provider
      registry composition, and reconciliation mapping tests.
- [ ] `cargo check -p rustok-pricing --all-features`
- [ ] Targeted pricing database, validation, rich/core invariant, correlation, and
      transport round-trip tests.
- [ ] `cargo check -p rustok-payment --all-features`
- [ ] Targeted payment collection error mapping plus owner lifecycle,
      compensation/execution canonical-key, legacy-payload replay, refund admission, and
      webhook adaptation tests.
- [ ] `cargo check -p rustok-fulfillment --all-features`
- [ ] Targeted fulfillment create/adopt/read, cancelled/unknown lifecycle, duplicate
      identity, partial set, and concurrent create tests.
- [ ] `cargo check -p rustok-cart --all-features`
- [ ] Targeted atomic cart admission, finalization, release, unknown lifecycle, and
      compensation snapshot tests.
- [ ] `cargo check -p rustok-marketplace --lib`
- [ ] `cargo check -p rustok-marketplace-ledger --all-targets`
- [ ] `cargo test -p rustok-marketplace-ledger`
- [x] `cargo check -p rustok-marketplace-seller --all-targets`
- [x] `cargo test -p rustok-marketplace-seller`
- [ ] `cargo check -p rustok-marketplace-seller-admin --all-features`
- [ ] `cargo check -p rustok-marketplace-listing --lib`
- [ ] `cargo test -p rustok-marketplace-listing`
- [ ] `cargo check -p rustok-marketplace-listing-admin --all-features`
- [ ] `cargo check -p rustok-server --features mod-marketplace`
- [ ] Targeted checkout, order identity/completion/compensation/settlement,
      payment/fulfillment execution, return-completion, marketplace financial recovery,
      seller balance transfer, remaining seller/listing lifecycle, localization, outbox
      replay/rollback, and tenant-isolation tests.

### Database/runtime

- [ ] Apply clean/upgraded SQLite/PostgreSQL/MySQL and rollback/reapply paths, respecting the
      intentionally irreversible listing provenance cutover.
- [ ] Specifically prove marketplace economics checkpoint identity, amount,
      immutability, tenant/order linkage, and cleanup on all supported backends.
- [ ] Prove order checkout identity backfill truthfulness, tenant/order integrity,
      operation/order/cart uniqueness, monotonic enrichment, rollback, legacy adoption,
      completion replay, compensation identity, payment settlement, and owner-port recovery
      on all supported backends.
- [ ] Prove payment compensation/execution adopts pre-cutover provider journal rows and
      never repeats an executing, succeeded, or reconciliation-required external effect.
- [ ] Prove fulfillment create/adopt/read returns one exact immutable set and routes
      cancelled/unknown lifecycle states to reconciliation under duplicate, concurrent,
      process-exit, restart, and upgraded metadata scenarios.
- [ ] Prove atomic cart admission, complete/release replay, unknown lifecycle,
      process-exit, and restart behavior through the mounted finalization/compensation paths.
- [ ] Execute receipt/event/outbox/provider-operation/checkpoint contention and restart scenarios.
- [ ] Execute seller/listing tenant isolation and cross-locale/provenance scenarios.
- [ ] Execute reversal observer/inbox/adaptation recovery and safe operator scenarios.
- [ ] Execute seller balance transfer replay, duplicate source, cumulative reference capacity,
      concurrent admission, projection rebuild, and append-only trigger scenarios.
- [ ] Prove declared routers and module-owned UI packages are mounted.
- [ ] Exercise authenticated REST/GraphQL/native checkout, recovery, compensation, seller
      admin, listing admin, reconciliation, and replay.
- [ ] Retain remote-profile and real payment/provider evidence.

## Immediate execution order

1. [x] Reaudit current checkout/order/payment/marketplace source and reopen false-complete P0s.
2. [x] Harden marketplace economics checkpoint migration source for backend parity and rollback.
3. [x] Add economics checkpoint concurrent insert adoption and exact conflict classification source.
4. [x] Add order-owned checkout operation identity storage, migration, journal, and typed reads.
5. [x] Publish the typed order identity port, populate/adopt it from staged checkout,
       and remove direct commerce JSON metadata/SQL identity reads.
6. [x] Complete idempotent `CheckoutCompletionPort` create/place/read source semantics.
7. [x] Cut staged checkout order creation/confirmation over to the completed owner port.
8. [x] Cut compensation over to typed order/payment owner ports and remove foreign
       services/journal access from the mounted compensation path.
9. [x] Cut payment and fulfillment stages plus pipeline recovery over to explicit
       payment, fulfillment, and order owner ports.
10. [ ] Finish raw public ecommerce port error removal and correlation-safe owner logging;
        central fail-closed transport sanitization plus channel, region, cart checkout,
        pricing, and payment collection mapper hardening are complete. Remaining owners and
        non-`PortError` envelopes stay open.
11. [x] Finish typed lifecycle and mounted storefront checkout source cutover: REST,
        GraphQL, native, root completion, payment owner/provider/webhook policy, order
        recovery/settlement/compensation, typed fulfillment recovery, and cart
        atomic/finalization/compensation all use staged or canonical typed paths.
        Compatibility source removal and execution evidence remain separate open tasks.
12. [x] Cut complete order projection consumers over to `CommerceOrderReadRuntime`:
        admin REST list/detail, mounted GraphQL list/detail with request context, and
        storefront HTTP detail/shared ownership use the typed owner port.
13. [x] Publish return/order-change detail/list operations on `OrderReadPort` and cut
        storefront return/order-change lists to the host-selected runtime.
14. [x] Cut GraphQL return/order-change detail/list reads to the scoped runtime with
        validated actor/channel/effective-locale context and compatible error shapes.
15. [x] Cut mounted admin return/order-change detail/list reads to the host-selected
        runtime while preserving `ORDERS_READ`, filters, clamped pagination, totals,
        public envelopes, request context, and existing mutation/payment/fulfillment ownership.
16. [ ] Run compile and mounted parity for the four admin post-order GET routes.
        The superseded GET handlers in `admin/returns.rs` and `admin/changes.rs`
        were already removed from the source; only compile/parity evidence remains.
17. [ ] Run checkout admission, duplicate request, kill-point, restart, and contention evidence.
18. [ ] Run checkpoint and order identity clean/upgraded/down/reapply and contention evidence on all supported databases.
19. [x] Mount authenticated request-scoped listing native composition.
20. [x] Publish listing GraphQL roots and replace the declared-unmounted adapter.
21. [ ] Add payout provider journal, webhook inbox, multi-order settlement orchestration, and
        reconciliation surfaces.
22. [ ] Run static verifiers and fix remaining source drift.
23. [ ] Compile remaining commerce/order/payment/Marketplace packages and server features.
24. [ ] Apply clean/upgraded migrations and targeted regression tests.
25. [ ] Run contention, restart, kill-point, tenant, locale, provenance, outbox, ledger
        transfer, and mounted transport scenarios.
26. [ ] Execute production-like payment and payout provider evidence.
27. [ ] Reassess FBA/FFA promotion strictly from retained evidence.

## Completed source waves retained for history

- [x] Complete durable return-completion admission and operator recovery source.
- [x] Create Marketplace root, seller owner, and seller FFA source.
- [x] Add seller receipts and exact-locale multilingual storage.
- [x] Create listing owner with terms, receipts, eligibility, and opt-in composition.
- [x] Add complete listing lifecycle events and remove direct write bypasses.
- [x] Backfill truthful legacy listing snapshots and remove mutable note columns.
- [x] Publish the initial module-owned listing FFA source package.
- [x] Define and atomically publish the sealed listing transactional outbox events.
- [x] Add listing permissions and workspace/admin feature registration.
- [x] Add immutable seller lifecycle/moderation event storage and bounded timeline reads.
- [x] Route onboarding review, suspension, and reactivation through atomic seller
      state + event + receipt completion.
- [x] Add typed marketplace allocation, commission, post-capture ledger, reversal recovery,
      adaptation-failure recovery, seller balance projections, and bucket-transfer primitives.
- [x] Extend seller event production to create/profile/onboarding-submit/member commands.
- [x] Add seller event history to native and GraphQL FFA transports.
- [x] Cut mounted checkout compensation over to typed order/payment owner ports while
      retaining fail-closed manual reconciliation for uncertain external outcomes.
- [x] Cut mounted payment, fulfillment, order settlement, and pipeline recovery over to
      owner ports while preserving canonical provider replay identities.
- [x] Add fail-closed public `PortError` transport sanitization and canonical typed
      lifecycle owner views without changing persisted or transport status strings.
- [x] Cut payment owner execution, order settlement, order/payment compensation, and
      mounted payment execution admission/replay over to typed owner lifecycle status views.
- [x] Mount fulfillment ensure/read recovery through the typed root factory and fail
      closed cancelled or unknown owner lifecycle states.
- [x] Cut order checkout recovery and mounted order projection validation over to
      `OrderStatusKind`.
- [x] Cut atomic cart admission, mounted finalization, and mounted compensation
      release/result validation over to canonical typed lifecycle views.
- [x] Cut payment core/refund/provider/webhook and mounted captured-state recovery over
      to canonical typed lifecycle views without changing persisted status strings.
- [x] Cut mounted REST, GraphQL, native, and root storefront checkout completion over to
      one staged recovery runtime with explicit idempotency and host provider composition.
- [x] Harden pricing and payment collection owner-port errors with stable public
      messages plus correlation-aware internal logging.
- [x] Publish and host-compose `OrderReadPort`, cut complete order projections across
      admin REST, mounted GraphQL, and storefront HTTP, extend the boundary to
      return/order-change projections, and cut storefront, GraphQL, and mounted admin
      post-order reads while preserving mutations, refunds, unmounted admin compatibility
      GET source, and unvalidated status.
- [x] Make marketplace financial integration an explicit optional Commerce capability:
      keep base Commerce marketplace-free, gate financial migrations/transports/listeners/
      workers, compose owner modules only through explicit capability features, and fail
      closed before capture when marketplace lines reach a base-only checkout.
- [x] Publish and host-compose Product catalog command ports, then cut mounted admin
      REST product create/update away from `CatalogService` with payload-bound write
      identity and stable public error mapping.
- [x] Cut mounted admin REST Product detail over to the host-selected Product read port
      while preserving locale fallback, request context, permissions, and public envelope.
- [x] Cut mounted admin REST Product list over to the optional host-selected Product
      read-port capability while preserving legacy filters, ordering, pagination, locale
      fallback, empty-title/default-shipping envelope, and source compatibility for existing
      Product read-port adapters.
- [x] Cut mounted admin GraphQL Product catalog reads to the host-selected Product read
      runtime/port with authenticated actor, request channel/locale context, bounded deadline,
      existing filter/pagination semantics, unchanged response projection, and safe stable
      public owner errors.
- [x] Publish the optional filtered storefront Product read capability and cut mounted
      storefront GraphQL catalog reads to the host-selected Product runtime/port without
      changing the existing published-list request, filter/pagination/channel semantics, or
      GraphQL projection.
- [x] Publish the optional Product schema-directory read capability on the host-selected
      Product read runtime and cut `productAttributes`, `catalogCategories`, and
      `productAttributeSchemas` away from direct `ProductCatalogSchemaService` construction.
- [x] Cut mounted `productEffectiveForm` to the host-selected Product schema read port,
      preserving tenant/permission/actor/channel/locale/deadline context and moving aggregate
      reconstruction plus invariant handling back behind the Product owner boundary.
- [x] Cut mounted `productAttributeValues` to the host-selected Product schema read port,
      preserving tenant/permission/actor/channel/locale/deadline context, the existing GraphQL
      projection, and shared stable Product public error mapping.
- [x] Cut mounted `storefrontCatalogSearchOptions` to existing Product schema-directory
      owner capabilities while preserving storefront admission, current tenant, required
      locale, request channel/deadline context, exact option projection, and stable public
      owner errors without adding a redundant Product port method.
- [x] Publish the optional legacy admin Product list compatibility capability and cut
      mounted legacy admin GraphQL `product` / `products` to the host-selected Product read
      runtime while preserving legacy detail/list admission, locale, filtering, ordering,
      pagination, title/shipping fallback, tags, telemetry, projection, and stable errors.
- [x] Cut mounted legacy storefront Product detail/list reads to host-selected Product
      capabilities with lifecycle/channel/inventory/localization and legacy list parity.
- [x] Make the Order post-order command boundary durable and replay-safe for change/return mutations, with caller-owned REST `Idempotency-Key` admission and typed conflict/corrupt-receipt failures; runtime and database evidence remains open.
- [x] Cut mounted REST Product delete/publish/unpublish lifecycle commands to the
      host-composed Product command runtime with required caller idempotency identity.
- [x] Cut mounted GraphQL Product create/update/publish/delete execution to the
      host-selected Product command runtime, preserve lifecycle public-error identities,
      complete Product Admin retry identity retention, and require non-null explicit caller
      idempotency with no compatibility-generated lifecycle identity.

## Audit 2026-09-25: Product owner-port diagnostic hardening

- [x] Remove raw Product owner-port error, tenant, variant, and context values from
      `rustok-product/src/ports/`; owner failures now retain bounded error-shape facts and
      correlation-safe context facts while exposing stable public `PortError` messages.
- [x] Account for every current `CommerceError` variant in the Product owner-port mapper,
      including an explicit `DuplicateSku` conflict envelope instead of an accidental fallback.
- [x] Extend `verify-ecommerce-public-port-error-safety-v2.mjs` with Product owner-port
      diagnostic guards and require the bounded context/error fact contract.
- [ ] Continue the broader correlation-safe mapper cleanup for remaining payment execution/
      compensation, fulfillment, inventory, customer, tax, promotion, remaining ecommerce
      adapters, and non-`PortError` public envelopes; compiler/runtime/test evidence remains
      maintainer-owned.

## Audit 2026-09-25: storefront auxiliary HTTP error safety

- [x] Remove raw `PortError`, tenant/cart identity, actor, channel, locale, deadline, and
      internal-code logging from the mounted storefront auxiliary controller path used by
      `/store/regions` and `/store/shipping-options`.
- [x] Remove the generic `Debug`-bounded storefront auxiliary public-error helper; its
      callers now emit stable status/error-kind facts without serializing owner error values.
- [x] Harden the legacy Product HTTP mapper in the same controller file so no unmounted
      compatibility branch retains a raw owner error diagnostic that could regress into a
      mounted path.
- [x] Extend `verify-ecommerce-public-port-error-safety-v2.mjs` to guard the storefront
      auxiliary controller and require its bounded diagnostic helpers.
- [ ] Continue the broader non-`PortError` public-envelope and mounted owner-boundary audit
      across remaining ecommerce controllers and transports.

## Audit 2026-09-25: mounted storefront Cart and Order error safety

- [x] Harden the mounted storefront Cart HTTP port mapper so raw `PortError`, tenant/cart
      identifiers, and internal public-code values are not serialized into diagnostics.
- [x] Harden the mounted storefront Order/Customer/Payment HTTP mappers so raw owner errors,
      request context, customer/order identifiers, and internal error messages are not logged.
- [x] Keep transport behavior stable while retaining bounded owner kind/code-length, identity
      presence, retryability, correlation, and HTTP status facts needed for diagnosis.
- [x] Extend `verify-ecommerce-public-port-error-safety-v2.mjs` to guard the mounted
      storefront Cart and Order controllers against regression.
- [ ] Continue the mounted non-`PortError` public-envelope audit and owner-port cleanup across
      remaining ecommerce controllers/transports.

## Audit correction 2026-09-25: active Admin Order command path

- [x] Confirm the mounted Admin Order controller is `controllers/admin/orders_owner_ports.rs`;
      the legacy `controllers/admin/orders.rs` had never been mounted.
- [x] Delete the unmounted legacy controller instead of keeping a second editable copy of the same
      routes; the read, mutation, and route-error-context verifiers now pin
      `controllers/admin/orders_owner_ports.rs` and fail if the duplicate is reintroduced.
- [x] Revert the accidental edits previously made to that unmounted legacy controller; no
      legacy command migration is claimed as completed.
- [x] Confirm the active controller already routes mark-paid, ship, deliver, and cancel through
      `OrderAdminCommandPort` with typed owner requests.
- [x] Fix the active command context so reads do not invent idempotency keys and writes require
      the caller-owned `Idempotency-Key` header and propagate it unchanged to the owner port.
- [x] Align the Admin Order/fulfillment and order-detail verifiers with the mounted
      `orders_owner_ports.rs` source.
- [ ] Continue the same active-path audit for remaining mounted Commerce controllers.

## Audit 2026-09-25: storefront line-item resolution error safety

- [x] Remove raw Product and Pricing `PortError` diagnostics from the mounted line-item
      resolution path; keep bounded owner kind/code-length, retryability, tenant/channel,
      correlation, and resource-shape facts.
- [x] Remove raw Inventory `CommerceError`, variant/product identifiers, channel values,
      and locale values from the line-item HTTP error boundary.
- [x] Extend `verify-ecommerce-public-port-error-safety-v2.mjs` with line-item resolution
      guards for the formerly raw Product/Pricing/Inventory diagnostics.
- [ ] Continue auditing mounted Commerce helper boundaries and provider adapters for raw
      owner error/context serialization.

## Audit 2026-09-25: Admin checkout-operation diagnostic boundary

- [x] Remove the redacted-`Debug` error wrapper from the mounted Admin checkout-operation
      HTTP mapper; the helper now accepts only the already-classified policy and emits bounded
      identity-state facts.
- [x] Rename diagnostic fields to explicit `*_state`/`*_length` semantics so logs cannot
      be mistaken for serialized tenant, actor, order, payment, or reservation identifiers.
- [x] Extend the ecommerce public-port safety verifier to forbid the previous raw/redacted
      diagnostic patterns and require the bounded Admin checkout-operation contract.
- [ ] Continue the same no-serialization rule across remaining mounted Commerce transport
      helpers and provider-adapter boundaries.

## Audit 2026-09-25: active Admin Order idempotency and cart lifecycle typing

- [x] Make mounted Admin Order read contexts free of synthetic idempotency keys.
- [x] Require a caller-owned `Idempotency-Key` header for mark-paid, ship, deliver, and
      cancel, validate its size, and propagate the exact key through `OrderAdminCommandPort`.
- [x] Remove raw owner error-code values from active Admin Order HTTP diagnostics; retain
      only bounded code-length, error-kind, retryability, identity shape, and status facts.
- [x] Replace the active storefront payment-collection guard's raw `cart.status == "completed"`
      comparison with `CartResponse::lifecycle_status()` and `CartStatus::Completed`.
- [x] Fail closed on unknown cart lifecycle values instead of treating them as a valid
      non-completed state.
- [x] Align Admin Order and order-detail verification scripts with the actually mounted
      `orders_owner_ports.rs` controller.
- [ ] Continue the same caller-owned idempotency and typed-lifecycle audit in remaining
      mounted Commerce write boundaries.

## Audit 2026-09-25: caller-owned Payment and Fulfillment idempotency

- [x] Require and propagate caller-owned `Idempotency-Key` headers for all mounted Admin
      Fulfillment writes: create, ship, deliver, reopen, reship, and cancel.
- [x] Remove payload-hash and resource/operation-derived synthetic Fulfillment idempotency
      keys; retry identity is now supplied explicitly by the caller.
- [x] Require and propagate caller-owned `Idempotency-Key` headers for mounted Admin Payment
      collection transitions (authorize/capture/cancel) and refund transitions (complete/cancel).
- [x] Keep existing caller-owned refund-creation idempotency and normalize Payment HTTP
      diagnostics to bounded owner-code length rather than internal code serialization.
- [x] Extend the ecommerce public-port verifier to reject generated Payment/Fulfillment keys
      and require caller-owned replay propagation.
- [ ] Continue the same idempotency review for any remaining mounted Commerce write boundary
      that crosses an owner port or provider.

## Audit 2026-09-25: storefront return idempotency contract

- [x] Require a caller-owned `Idempotency-Key` for storefront order-return creation and
      propagate the exact key to `OrderPostOrderCommandPort`.
- [x] Expose the required write-operation header in the affected Admin Order, Admin
      Fulfillment, Admin Payment, and storefront return OpenAPI contracts.
- [x] Keep read contexts free of invented idempotency keys so reads remain observational
      and cannot accidentally claim a write replay identity.
- [ ] Continue auditing remaining mounted write endpoints for explicit caller-owned replay
      identity and consistent OpenAPI contracts.

## Change rules

1. Update this file with every completed or newly discovered ecommerce task.
2. Keep owner plans, registries, manifests, guards, and this plan aligned.
3. Owner modules retain policy, persistence, receipts/events, and commands.
4. Family roots and hosts only compose typed ports and FFA packages.
5. Do not invent legacy actor, locale, provider, or financial facts during migration.
6. Update `docs/modules/registry.md` only when an FFA/FBA status changes.
7. Marketplace names must preserve `rustok-marketplace-*` / `marketplace_*` identity.
8. Do not restore a `[x]` for an audited invariant until every production path and the
   required retained evidence satisfy it.

## References

- [Commerce documentation](./README.md)
- [Commerce FBA registry](../contracts/commerce-fba-registry.json)
- [Public ecommerce port error safety](./public-port-error-safety.md)
- [Order read port](../../rustok-order/docs/order-read-port.md)
- [Order checkout compensation contract](../../rustok-order/contracts/order-checkout-compensation.json)
- [Order checkout payment settlement contract](../../rustok-order/contracts/order-checkout-payment-settlement.json)
- [Payment FBA registry](../../rustok-payment/contracts/payment-fba-registry.json)
- [Payment checkout compensation contract](../../rustok-payment/contracts/payment-checkout-compensation.json)
- [Payment checkout execution contract](../../rustok-payment/contracts/payment-checkout-execution.json)
- [Fulfillment checkout execution contract](../../rustok-fulfillment/contracts/fulfillment-checkout-execution.json)
- [Marketplace root plan](../../rustok-marketplace/docs/implementation-plan.md)
- [Marketplace root FBA registry](../../rustok-marketplace/contracts/marketplace-fba-registry.json)
- [Marketplace ledger FBA registry](../../rustok-marketplace/contracts/marketplace-fba-registry.json)
- [Seller balance transfer contract](../../rustok-marketplace-balance/contracts/seller-balance-transfer-v1.json)
- [Marketplace seller plan](../../rustok-marketplace-seller/docs/implementation-plan.md)
- [Marketplace listing plan](../../rustok-marketplace-listing/docs/implementation-plan.md)

## 2026-10-18 diagnostic guard and authenticated-scope continuation

The three outstanding Product HTTP / GraphQL helper source guards now follow current
owner boundaries instead of removed Commerce umbrella variants/direct command calls.
Typed shared Product reads and mounted Product read/command ports have separate bounded
mapper assertions. Mapper-body extraction no longer accidentally includes idempotency
hashing and treats its formatting as an error-payload leak. Archive and current request/
header delegation are included. Product error-policy checks target rustok-product errors;
Order helper checks target PortError rather than the owner's internal error enum.

Source review also fixed actual production defects rather than only changing guards:

- Product shared/mounted handlers check tenant/auth/request principal agreement before IO
  and receipt admission; command/delegated routes retain permissions and retry identity.
  Media maintenance delegates to that same scope rule, preserving its existing public code.
- Mounted Product read contexts preserve upstream correlation IDs. Storefront Order
  context carries request correlation/locale/channel and permission claims, with a fresh
  opaque correlation only when no RequestContext exists, not an order-UUID-derived value.
- Storefront Order helper rejects mismatched authenticated dimensions before customer and
  owner reads; Forbidden is distinct from validation at the GraphQL public boundary.
  Missing trusted tenant context returns a static unavailable envelope, not framework detail.
- Shipping-option profile validation returns static public policy text. Owner validation
  detail, raw error Debug/UUID/slug fields were removed from that helper's mapper log.
  This does not affect Product's receipt-aware Shipping Profile admission.

Executed: all three corrected standalone source guards, Product shipping admission,
catalog schema/receipts and Media retention guards pass. Four changed Rust sources
pass WASM formatting/idempotence checks; this is not a Rust build or cargo fmt check.
Four added Rust unit scenario sources cover mixed authenticated scope, sanitized HTTP
owner error envelopes, static Shipping validation messages and distinct Order Forbidden.
They are unrun. No test suite was executed per maintainer instruction; cargo/rustc,
mounted extractors, real owner/database/transport execution and CI remain unverified.
Diagnostic evidence metadata records source execution separately from runtime proof.
Broader ecommerce mapper cleanup, authorization revocation fencing and pending-request
recovery are not claimed complete. Finish correlation-safe mapper cleanup remains a
separate tracked gate.

## Return-restock identity source evidence

Date: 2026-10-31. Ordinary bounded Product step-8 continuation on
`arena/71cd6d1f-rustok`, base `16cb22206ca19de8218f47a1056d946105c7b09f`;
observed main `920c0e3f5c4bfb6698caedfbc683684f4c51fa0c`. This is not an audit
cursor, commit/integration, module-readiness promotion or full step-8 handoff.

### Implemented source contract

- [x] Add a mandatory bounded saved-SKU/quantity batch on the existing selected
      `OrderReadPort`, backed by one tenant/Order-joined, price-free owner query. No
      whole priced Order, Catalog/Pricing refresh, provider switch or embedded fallback.
- [x] Validate operator and complete owner-response scope/sets/quantity before
      resolution effects; freeze parent/item facts through owner completion. Only explicit
      SKU-less Order bindings plan no stock. Native/REST/GraphQL share the existing service.
- [x] Inventory validates canonical context and 1..=1024 distinct items of one return;
      proves all Variants before tenant-less item/reservation reads, takes sorted item/level
      locks, refuses missing/ambiguous allocation/levels and terminal history, and proves
      saved locations' tenants without fresh publication/channel visibility. Fresh writes lock
      unarchived receiving locations in sorted UUID order before levels/receipts; archived receipt
      replay is read-only and does not require an active location.
- [x] Preserve the existing `inventory_return_restocks` receipt and applied schema.
      Exact replay correlates tenant/return/item/Order-line/item/quantity and saved location,
      without current reservation selection or timestamp writes. Global PK conflicts cannot
      adopt another tenant's receipt. All new receipts and checked stock additions share
      one Inventory transaction; no reservation/counter/metadata repair or relocation occurs.
- [x] Enforce positive bounded budgets; fully correlate Inventory outcome before the
      separate Commerce checkpoint. Recover only with original operator intent/return-item
      identities. Nonretryable owner advice parks reconciliation, not no-effect inference,
      automatic compensation, key rotation or success. Journal notes are bounded projections;
      the caller retains the original typed cause/advice.

The [accepted amendment](../../../../DECISIONS/2026-10-21-shipment-stock-port-and-return-restock.md#return-restock-identity-amendment-2026-10-31)
and [source evidence](../contracts/evidence/return-restock-identity-source.json) own the detailed
limits. Exact historical replay still requires retained tenant/Variant item and saved-location
proof; missing identity is not backfilled. Operator physical inspection authorizes restock;
this slice does not certify historical shipped/restored unit arithmetic or lifecycle overlap.
No new receipt, migration, ledger, stock event publisher or public client DTO exists.

### Archived receiving-location correction (2026-10-31)

The initial source handoff declared 32 Rust/19 MJS definitions, all unrun. Targeted review
found a real source/storage mismatch: fresh stock was allowed at an archived location, while
`m20260713_000021_bound_reservation_metadata_and_inactive_locations` rejects nonzero quantities
there on both PostgreSQL and SQLite. Such a write would be rolled back and mapped to generic
retryable storage unavailability, not an actionable history refusal.

The correction keeps that potentially applied migration unchanged. Native Inventory now locks
all distinct fresh receiving locations in UUID order after tenant/Variant item proof and before
levels/receipts. It uses the canonical location `is_active()` rule and refuses archived writes
with nonretryable `inventory.return_restock_location_archived`; Commerce retains that bounded
code and parks the original operation for reconciliation. A replay location cache is not fresh
write proof. Hidden but unarchived saved locations still need no fresh channel/publication
eligibility. Archived exact replay does not activate a location or modify stock/receipts.

One additional Rust regression source installs the real storage guard and covers hidden active
movement, archived exact replay, fresh/mixed-batch refusal and unchanged stock/receipt/location
metadata. Four additional MJS mutation definitions retain receiving preflight, active-state
refusal, exclusive lock and deterministic distinct lock order. They are all unrun. There is no
new warehouse, migration, receipt or operator reactivation workflow; explicit owner reconciliation
of a closed saved location remains required, never relocation, key rotation or compensation.

SeaORM 2.0.2 executor source was also inspected: `exec_without_returning` returns the driver's
`rows_affected()` directly. This supports the source-level 0/1 fence branch; PostgreSQL/SQLite
outcomes, lock/archival races, fixture execution and all tests remain unverified. Shipment/cancel/
reopen remains the next separate tail rather than being advanced over this correction.

### Source checks and maintainer evidence

Added **33 Rust and 23 MJS regression definitions**, all unrun. Independent source inventory
confirms the counts and no removed Rust regression names. The 23 MJS definitions contain
one positive control, 21 source-mutation cases and one evidence-mutation case. Static anchor
inspection found all 21 source anchors; it did not apply mutations or execute those tests.

Executed scoped checks (not tests, Rust compilation or provider/SQL execution):

- All 15 focused read-only guards pass, including return identity, Order read/diagnostics,
  selected storefront/operator composition, return-decision/error/refund binding, checkout
  adoption, Inventory context, FBA registry/evidence and constructor-arity guards. The initial
  three guard failures were reviewed against actual selected-owner composition and refreshed
  current source/evidence projections, without changing runtime consumers to satisfy guards.
- Nine Rust files pass Tree-sitter syntax and Scalar rust-fmt 0.3.0 edition-2024 formatting/
  second-pass idempotence. Six MJS files pass Node syntax and Prettier 3.7.4; four JSON files
  parse. None of these tools resolves Rust types, imports, traits, lifetimes or features.
- Targeted source shape checks cover 39 DTO constructions and all 22 native restock calls,
  including calls inside macro token trees; the native command receives explicit context.
  Repository caller/adapter searches found only the existing native adapter and test double,
  both declaring the mandatory seventh method. This is not macro expansion or type proof.
- All 666 tracked migration files compare byte-for-byte with HEAD, with no new migration.
  The existing return ledger and previous adoption migrations are unchanged. No schema or
  data operation ran. Local links/new anchors and `git diff --check` are checked separately
  and recorded in the source evidence.

Maintainer execution must verify SeaORM affected-row/no-insert behavior, PostgreSQL/SQLite
locks and rollback, fixture/FK/archive assumptions, contention and crash/recovery behavior;
source checks do not establish these properties.

Maintainer commands (not executed here):

```bash
cargo test -p rustok-order --lib inventory_binding_tests
cargo test -p rustok-inventory --lib return_restock::tests
cargo test -p rustok-commerce --lib return_restock::tests
cargo test -p rustok-commerce --lib return_completion_orchestration::tests
cargo test -p rustok-commerce --test order_inventory_reservation_test
npm run test:verify:commerce:return-restock-identity
```

- [ ] Compile and execute targeted source regressions; run PostgreSQL/SQLite native
      tenant/collision/checked-overflow/rollback/contention and replay-after-interruption evidence.
- [ ] Verify mounted REST/GraphQL/native behavior and selected/remote capability failures.
- [x] Implement the bounded shipment/cancel/reopen source tail through selected saved Order
      bindings and tenant/Variant/original-allocation proof; see the separate source handoff below.
      Historical cancelled reopening still requires retained native proof, never guessed history.
- [ ] Compile and execute the separate shipment/cancel/reopen regressions and runtime gates.
- [ ] Complete stock event/outbox/Index convergence and historical movement/lifecycle overlap
      policy. No automatic historical backfill or movement ledger is introduced by this slice.

Broader gates were also attempted without bypass flags: the scoped remediation diff invariants
pass, but its architecture phase and the direct architecture guard fail because `cargo` is
absent. The canonical documentation gate exits 1 with 44 errors (ADR registry/metadata,
topology and missing links outside this return slice). No broader gate, package aggregate,
workflow or CI success is claimed. Tests remain with the maintainer.
Step 8 remains in progress; unrelated Pricing/Cart/Inventory-adoption handoffs stay intact.

No-goods decisions do not acquire an Inventory/binding-read dependency or impose stock-batch
quotas on financial-only returns. Parent tenant/Order/return/completed-status scope remains
mandatory; a nonempty stock decision must still freeze and correlate all required item facts.

## Shipment-stock provenance source evidence

Date: 2026-11-01. Status: `source_implemented_runtime_unvalidated`. Ordinary Product step-8
continuation on `arena/71cd6d1f-rustok`, base `16cb22206ca19de8218f47a1056d946105c7b09f`;
observed main `920c0e3f5c4bfb6698caedfbc683684f4c51fa0c` is not refreshed/integrated evidence.
No audit cursor, commit, readiness promotion or full step-8 completion is claimed.

### Implemented source boundary

- [x] F owns lifecycle/counters and the `ShipmentStockPort::prepare` / `PreparedShipmentStock::apply`
      consumer protocol. C composes the selected price-free saved Order binding read before carrier
      or F write transaction. The opaque plan is checked against complete locked F facts; peer I/O
      cannot run inside F's transaction. F remains a leaf without Order/Inventory dependencies.
- [x] I owns native checked physical arithmetic and original allocation/location provenance.
      Prove all Variants' tenants before tenant-less items; lock lines and items deterministically,
      reject missing/ambiguous/terminal allocation, retain consumed-zero audit rows, and never pick
      an oldest global row. Positive budgets cap at 30 seconds and decrease before carrier/apply.
      These phase checks are not database statement timeouts.
- [x] Add Inventory's `m20261101_000025_create_shipment_stock_proofs`. Its private table binds the global
      F-item key to tenant/Order/F/line, saved nullable Variant, original item/reservation/location,
      planned and cumulative shipped/outstanding restored units. Initial key probes roll back with
      no stock/reservation writes; native movement/proof/F progress/provider checkpoint commit on
      F's one transaction. Nonempty down refuses. Migration execution remains unverified.
- [x] Refuse unknown historical movement, zero/deleted/cancelled-state inference, changed saved
      identity, overflow, archived original location or insufficient unreserved restored units.
      No historical backfill, allocation reselection, warehouse relocation, Product/Pricing refresh,
      existing return-item PK change or applied migration payload rewrite is introduced.
- [x] Serialize shipment/return overlap on I's item locks. Retained return-restock facts block
      restoration/reconsumption of that line; outstanding native restored units block fresh return
      restock. Exact return receipt replay stays read-only and precedes the new table dependency.
      This conservative refusal is not unpaid-return policy or partial-inspection top-up support.
- [x] Keep failing Unconfigured and explicit Noop opt-out. Fresh empty typed scope is unknown,
      not SKU-less: native composition refuses; only explicit Noop may admit the empty batch.
      Pending cancel, delivery and undo-delivery do not acquire stock dependencies. Creation and
      complete native projections are bounded to 1024 items; oversized retained work refuses
      without truncation/deletion. Paginated child reads have a checked aggregate SQL probe bound.
- [x] F claims/releases only Pending/uninvoked Executing rows with null result/reference/completion/
      commit markers. One unresolved predicate fences siblings, legacy `provider_error`, malformed
      Pending and incomplete Committed. SQLite acquires a writer fence before claim-local reads.
      Explicit operator no-effect resolution requeues the same Recon/ERROR identity Pending only
      without retained reference/result/commit evidence; success resolution preserves and CASes
      the observed reference. ERROR never automatically authorizes Executing. The worklist excludes
      Executing until explicit stale quarantine and orders by UpdatedAt/Id.
- [x] Register forward-only F `m20261101_000121_enforce_provider_effect_admission`, after
      `m20261003_000120_create_checkout_identity_anchor`, without historical row/payload rewrite.
      Its PostgreSQL/SQLite guards match runtime admission/recovery; raw fixtures install it last.
      Both new I/F migrations remain unexecuted and require a drained, coordinated writer rollout.
      Local recovery validates current read policy/budget before journal access, retains the literal
      saved key before write admission, strips private request descriptors and never calls a carrier.
      Recovery/native wrappers deduct journal/receipt-read time before preparation rather than
      refreshing the current relative deadline.
      Committed recovery needs no O/I; kernel deliver/reopen receipts bind the request and exact
      response on their local transaction. Plain domain methods do not provide those kernel receipts.
- [x] C preserves selected F precedence, refuses one-sided cancellation capabilities, freezes
      bounded page totals/full child sets, and asks the owner for pending-only conditional cancel.
      HTTP/GraphQL preserve canonical principal, permission/scope claims and request correlation;
      GraphQL lifecycle/create helpers verify Auth/Tenant/target scope. Five lifecycle fields now
      require caller-owned keys of 1..=191 bytes. Distinct later intents need distinct keys; the
      separate GraphQL create identity is unchanged. Recovery never regenerates historical hashes.

The [owning ADR amendment](../../../../DECISIONS/2026-10-21-shipment-stock-port-and-return-restock.md#shipment-identity-and-native-movement-provenance-amendment-2026-11-01)
and [source record](../contracts/evidence/shipment-stock-provenance-source.json) define this
bounded implementation. Plans are per-call in-memory projections, not durable receipts,
authorization, carrier-outcome evidence or cross-owner distributed atomicity.

### Targeted shipment correction (2026-11-01; not an audit)

The requested source recheck corrected terminal Cancelled/Shipped shortcuts that bypassed the
original key/payload, and moved pending-only fresh preconditions behind committed replay.
Retained tenant/Fulfillment/literal-key lookup pins the original provider before mutable shipping
option selection; admission/claim is parent-serialized and refuses bounded cross-provider
ambiguity including Pending/Committed rows. Committed replay rereads the native projection.
Delivered reship freezes/rechecks its movement-free native scope and original budget without O/I.

Late validated provider success is retained in quarantine, never discarded, automatically
promoted or overwritten by contradictory callbacks. The unapplied F121 guard preserves every
nonnull result/reference, and permits explicit identical success resolution without replacing
stored JSON/reference/completion time. Stale-execution quarantine also preserves an already
saved completion timestamp. Lifecycle and create-label callers honor quarantine;
known unavailable registry preflight leaves the original uninvoked intent Pending. Native
create-label `ProviderSucceeded` resumes label persistence/checkpoint with its saved result and
without another carrier call; only Committed is an immediate local-completion replay.

Pending cancellation reopens Pending when actual `shipped_at` and item shipped progress are
absent (the outer ActiveValue wrapper is not evidence). Owner recovery compares literal saved
keys without trimming; the legacy-key regression now includes surrounding whitespace. Native
Inventory checks elapsed budget after awaited locks/reads, before/between writes and on return;
preparation still rolls back on refusal. F carries that budget through root reads, progress
receipt admission, local reship and final stock/receipt commit gates. Lifecycle item reads use
the complete 1024-item bound, including movement-free progress and local recovery.

HTTP helper scope agreement is defensive: the canonical RequestContext extractor already
checks Auth/Tenant/channel consistency; this is not evidence of an upstream HTTP vulnerability.
GraphQL also rejects a contradictory supplied RequestContext, preserving its existing absent-
context embedded fallback. No new actor/role fallback or unrelated audit work is introduced.

Thirteen Rust regression definitions and ten Node mutation definitions were added in this review;
all remain uncompiled/unrun. Source/parse/format checks do not certify database or carrier races.

### Focused regression sources (unrun)

58 focused Rust definitions are declared, uncompiled and unexecuted: 16 physical Commerce cases,
22 leaf F owner cases, 2 selected-recovery cases, 5 selected-pagination cases, 7 I scope/budget
cases, 4 internal F current-schema/outcome cases and 2 HTTP context cases. The evidence selects
these four internal cases explicitly; unrelated pre-existing tests are not counted.
They cover partial ship/deliver/cancel/reopen accounting, protected reservations, missing/ambiguous/
terminal/history/archive/overflow refusals, return overlap/exact replay, global proof collision,
preparation rollback, late local failure and real Manual result recovery without a registry,
header-only/Noop, immutable keys/context, bounded projections and pending-only cancellation.
The companion Node module declares 30 source-mutation cases, all unrun and maintainer-only.
These include current-schema registration, original budgets, explicit no-effect resolution and
retained-reference admission. Marker cases are not database/provider behavior tests.

Maintainer commands, not executed by the agent:

```bash
cargo check -p rustok-inventory
cargo check -p rustok-fulfillment
cargo check -p rustok-commerce
cargo test -p rustok-commerce --test order_inventory_reservation_test shipment_stock_provenance
cargo test -p rustok-fulfillment --test shipment_stock_owner_test
cargo test -p rustok-fulfillment --test provider_operation_journal_test
cargo test -p rustok-fulfillment --lib services::provider_operation_recovery::tests
cargo test -p rustok-commerce --lib services::order_cancellation::selected_fulfillment_tests
cargo test -p rustok-commerce --lib services::fulfillment_reconciliation::tests
cargo test -p rustok-inventory --lib shipment_stock::scope::tests
cargo test -p rustok-commerce --lib controllers::admin::fulfillments::shipment_context_tests
cargo test -p rustok-commerce --test graphql_runtime_parity_test
npm run test:verify:commerce:shipment-stock-provenance
```

Read-only source guard: `npm run verify:commerce:shipment-stock-provenance`.
Post-review checks passed: six pure source guards, syntax/unchanged final formatting for 54
selected Rust files, seven Node syntax checks, focused 58/30 definition/JSON integrity, and
211 relative documentation targets across 16 owner/handoff documents. The three historical
F111/F113/I024 migration payloads remain byte-identical to the recorded source base.
Source guards, Tree-sitter parsing, JSON/Node syntax checks and WASM formatting do not establish
Rust types, SQL semantics or runtime behavior. Cargo/rustc are unavailable in this environment;
tests remain with the maintainer. Do not rerun previous adoption one-shot edit scripts.

### Remaining gates

- [ ] Rust compilation and all targeted regressions; actual migration installation/rollback.
- [ ] PostgreSQL/SQLite locks, collisions, simultaneous callers, aggregate arithmetic, transaction
      upgrade/rollback and restart/lost-response evidence. Preparation does not reserve a future
      carrier window; any later failure must preserve the known/unknown provider outcome honestly.
- [ ] Mounted HTTP/GraphQL/native parity, human/OAuth principal scope, selected/unavailable/remote
      owner adapters, current-context recovery and legacy retained-state reconciliation.
- [ ] Unpaid-return eligibility and incremental partial-inspection top-ups; no new receipt identity
      may be invented from a changed restock amount.
- [ ] Full stock event/outbox/Index invalidation, Order projection and deployment convergence.

Product step 8 remains open. Historical proof is never manufactured to make a gate green.

## Native stock outbox continuation source evidence

Native I now owns canonical `InventoryUpdated` construction/publication alongside its physical
stock/proof/return-receipt effects. Shipment uses the supplied F transaction; new returned
stock uses I's existing transaction. C composition and the frozen return plan are unchanged;
no substitute C/host stock publisher or new SDK capability/schema/migration exists. Publication
failure cannot acknowledge event-less local stock. It does not compensate external carrier,
Order/financial effects or a separate C checkpoint.

The [Inventory API](../../rustok-inventory/CRATE_API.md#native-stock-outbox-2026-11-01-source-only)
and [evidence](../../rustok-inventory/contracts/evidence/native-stock-outbox-source.json)
preserve descriptive global availability, per-physically-changed-level invalidation even
when available counters match, preparation/replay/SKU-less exclusions, tenant ownership,
representability and current-human actor semantics. Canonical unconditional Outbox writes
now reject zero-row insertion; the exact write-once replay contract is not changed.

Nine additional physical SQLite regression definitions are a child of the registered
`order_inventory_reservation_test` target; five pure I and two Outbox definitions complete
the 16 added Rust cases. Ten source-guard mutation definitions are also supplied. **None were
compiled or run.** The earlier 58 Rust/30 Node shipment/recovery packet remains unrun.
Source-only checks do not establish SQL, concurrency, runtime delivery, mounted or remote
certification. Existing Search consumes invalidation and refetches live state. Reservation facts
are now source-wired in the later continuation below; real delivery, generic Index and consumer
durability/restart remain open. Unpaid-return
policy and inspection top-ups remain separate. Product step 8 is not complete.

## Anonymous Inventory quantity prerequisite (2026-11-01)

The next reservation-notification trace found an owner allocation defect: quantity release
selected arbitrary active rows and drained level counters independently. The Inventory owner
now plans only proved anonymous rows, binds reductions to exact original tenant locations,
aggregates all consumers' protected claims and requires exact-one transactional effects. Explicit
Cart/Order/line selectors refuse; checkout continues through the selected identity capability.

See the [owner plan](../../rustok-inventory/docs/implementation-plan.md#anonymous-quantity-reservation-release-2026-11-01-source-only)
and [source evidence](../../rustok-inventory/contracts/evidence/quantity-release-source.json).
There are **27 additional Rust/10 Node definitions, all uncompiled/unrun**; prior adoption,
shipment and physical-stock counts/statuses are unchanged. This is a prerequisite fix, not
reservation notification implementation or Product step-8 completion by itself. The later
reservation-fact source continuation below wires Inventory facts/current context/typed consumers;
canonical Rust digests and actual delivery/consumer
wiring, Search refetch and generic Index/restart/lag proof remain open. Existing v1 snapshots
must not clamp or prohibit legitimate `continue` backorders, and Product-owned revision/ledger
refresh events must not be reused as Inventory facts.

## Inventory reservation fact/delivery continuation (2026-11-01; source only)

After the anonymous prerequisite, Inventory now publishes quantity-free sealed
`inventory.reservation.changed` v1 on fresh positive identity/quantity reserve/release, in the
same counter/receipt transaction. Current `PortContext` reaches owner services from ports and
authenticated native calls. Exact replay/released replay/zero/adoption publish nothing; quantity
commands gain no durable receipt. Signed responses share one bounded checked evaluator, not
per-level saturation. C/host never publishes on Inventory's behalf or invents Product revisions.

Existing Core/Memory module listeners now offer bounded lifecycle-owned awaited sealed delivery.
Both configured profiles reach explicit Search refetch and durable artifact subscription intake;
Iggy accepts the original frame before required local acknowledgement. Local failure retains
that identity for Outbox retry, potentially resending remotely: at-least-once, not distributed
atomicity or persistent remote receive/ACK. Search serializes PostgreSQL Product writes/rebuilds/
deletes before fresh reads; its direct-table projection is not generic Index or sellability.

See the [Inventory owner plan](../../rustok-inventory/docs/implementation-plan.md#reservation-fact-delivery-continuation-2026-11-01-source-only)
and [source packet](../../rustok-inventory/contracts/evidence/reservation-events-source.json).
**34 additional Rust/10 Node definitions are uncompiled/unrun.** Canonical Rust digests,
PostgreSQL/MySQL locks/rollback, real relay/Iggy/cursor/restart/DLQ/Search ordering and mounted/
remote/deployment evidence remain open. Inventory-owned generic Index source/revision/consumer
is still missing; Product refresh is not an alternative. **Product step 8 remains incomplete.**

## Inventory catalog deletion source evidence

The Inventory → generic Index continuation first hardens the real native Product deletion path.
[Inventory owns](../../rustok-inventory/CRATE_API.md#catalog-deletion-safety-2026-11-01-source-only)
positive tenant/item proof, any-reference reservation/shipment/return retention, complete bounded
zero-level planning, original-location/current locks and exact effects. Product owns the full
child graph, publication/default-SKU policy, enclosing transaction and rollback; Commerce only
maps the canonical finite public policies for HTTP/GraphQL. No host SQL, fake absence/tombstone,
stock disposal, history purge or new Inventory event/revision is introduced.

The [source packet](../../rustok-inventory/contracts/evidence/catalog-deletion-source.json)
records 31 new Rust/10 Node definitions, all uncompiled/unrun. Fifteen Commerce persistence
sources are registered under `catalog_service_test`, using full local owner/price/event snapshots,
separate nullable shipment-proof snapshots, four ignored-delete rollback fixtures and immutable
refusal-receipt replay. Two HTTP and two GraphQL sources cover bounded copy and current
correlation; provider retry advice cannot stand in for actual finalized receipt classes.
Only the existing deletion-success event fixture changes initial stock from 10 to 0.

I026 adds three lookup indexes after real Inventory history migrations; it has not run and
requires controlled backend rollout/query-plan evidence. Applied migration bytes and receipt
keys remain unchanged. PostgreSQL READ COMMITTED contention, MySQL current locking reads,
SQLite conflicts/trigger rollback, actual receipt finalization/replay and mounted/native/remote
transports require maintainer execution. Leptos remaining CRUD uses generic GraphQL gateway/
redaction and non-durable retained keys; full actionable recovery parity and a general
retirement workflow are incomplete. No new destructive SKU UI is enabled. Generic Index and
Product step 8 remain open; no runtime/readiness promotion or distributed atomicity is claimed.

## Selected Inventory Index consumer (2026-11-02; source only)

Distribution now authors the actual native Inventory schema/source/sealed handler bridge and
Index owns durable min-version/stale-fenced persistence, original-ID initial enqueue and bounded
ModuleWork replay. Current authenticated service authority is independent of Product/event/
baseline actors; no Product revision or refresh proxy is introduced. Existing Product and remote
consumers remain selected separately. [Actual contract](../../rustok-distribution/docs/inventory-index.md)
and [source packet](../../rustok-inventory/contracts/evidence/source-index-consumer-source.json).

- [ ] Integrate failed-job retry and original-job operator recovery, then cross-client recovery.
- [ ] Compile/run focused definitions; validate current credentials/policy, SQL/concurrency/broker/
      restart/deployment and older-baseline cutover. No historical facts or checkpoint reset inferred.
- [ ] Admit full downstream Product step-8 evidence. Source/worker registration and initial pending
      enqueue are authored only; no test/build/runtime/readiness evidence is claimed here.

## Commerce extraction boundary review (2026-11-22)

The mounted storefront checkout obtains the authoritative optional public `ProductCatalogReadPort`
from host composition, without a Product runtime carrier in Order Storefront. It runs a staged process with durable operation identities,
leases, checkpoints, compensation and transactional operation events. See
[`storefront_staged_checkout_runtime.rs`](../src/storefront_staged_checkout_runtime.rs),
[`staged_checkout.rs`](../src/services/staged_checkout.rs), and
[`checkout_operation.rs`](../src/services/checkout_operation.rs).

Mounted GraphQL schema attachment requires the selected Commerce Payment read and command
runtimes. Mounted HTTP composition requires its Payment provider registry, admin reads, and
admin collection/refund commands. The server already publishes these dependencies through
its Commerce host composition. Embedded adapters remain available for direct composition.

Commerce GraphQL reads Product-owned brand links from the selected Product catalog projection.
Brand records and the historical association fallback still run through Brand-owned services.
The legacy manual fulfillment facade reads Order and line-item snapshots through `OrderReadPort`.
It rejects a mismatched tenant, order or line-item owner before it creates a fulfillment.
Mounted admin fulfillment creation already delegates through its owner ports.

The mounted storefront wrapper still constructs local Cart, Inventory, Region and Customer
providers. Cart preparation uses a native atomic handle with a pricing callback. Commerce must
define how preparation, retries and compensation work across independent storage before
switching that stage to RPC. The checkout journal verifies new Cart bindings through
`CartCheckoutIdentityReadPort`. It reads only the tenant-scoped identity, with an internal
capability claim. The storefront still authorizes the buyer before checkout. A retained
operation replays by key and request hash before consulting the Cart owner. The mounted
runtime supplies the current in-process Cart provider. Order
and Payment checkpoint checks still read the shared database, and the journal has foreign
keys into all three owner tables. Remote participation requires a storage migration and
tenant-scoped owner evidence that retains the write-once Payment binding. The paid-order
label sweep still queries Order and Fulfillment storage together.
The embedded checkout composes local owner services. The consumer registry continues to
record `remote_profile = not_enabled`.

Static call-graph totals require classification by production path, contract use and storage
ownership. Synchronous owner commands remain appropriate when the next stage needs their
result. Outbox publishes committed facts. Recovery must retain operation identities and
reconcile unknown outcomes across network failures.

The staged checkout, Fulfillment boundary and Inventory adoption source verifiers now follow
the current source layout and Inventory tenant-proof ordering. The Payment route guards verify
that mounted composition requires the selected providers.

The checkout service integration suite passed 23 of 34 scenarios in the working tree.
The same 11 cases failed on clean `ed99a87e77` with the same Product, Inventory, Tax
and Fulfillment setup or error expectations. The focused owner-boundary tests are the
runtime evidence for this change. A full remote checkout profile still needs its own
runtime validation.

The Cart identity continuation passed both focused checkout operation tests. The full
checkout service suite passed 24 of 35 scenarios, with the same 11 failing case names
as the prior clean baseline. The new admission test covers tenant and capability
rejection, an unavailable Cart owner and replay from the journal.


### Native storefront preparation: selected Pricing read port

Native payment creation and delivery context changes use the host-selected
`Arc<dyn PricingReadPort>` before sending the guarded Cart update. The server
uses a registered provider when available, or composes the built-in Pricing
owner with the selected Product catalog port. Repricing does not fall back to a
local Pricing or Product adapter. Standalone payment collection reads do not
require repricing.

Staged checkout through REST, GraphQL and native Order also receives the
host-selected Pricing read port. Missing Pricing fails at the first new SKU
quote, not at request admission. Authorized completed replay and recovery with
a stored Cart lock do not request new quotes. Cart admission, pricing proof
validation and the atomic write remain with the same Cart owner.

Native delivery-country changes read `region.read_projection` through the
server-selected `RegionReadPort` after Cart admission. Missing or unavailable
Region and mismatched tenant projections stop the change before Cart writes.
Selecting a delivery option without changing country does not require this
port.

Native payment preparation uses the same selected Region owner to resolve
metadata for a new collection when the saved Cart carries a region or country.
It preserves Cart repricing and the reusable-collection lookup before metadata
resolution. An unavailable or mismatched Region prevents the Payment create
command, while a reusable collection or an unscoped Cart needs no Region.
Staged checkout (REST, GraphQL, and native Order) also uses the server-selected
Region port to build a fresh plan when a region or country is supplied. A
retryable Region failure preserves the Cart lock and lets the same key resume.
A stored plan or completed replay does not re-read Region. Cart's transactional
tax-policy read stays within the Cart owner transaction.

REST and GraphQL payment preparation likewise use the selected Region port
only for new collection metadata and only when the cart carries a region or
country. They reuse an existing collection without Region after the existing
Cart admission and repricing. Region denial never falls back to local storage
or issues the Payment create command.

REST and GraphQL cart creation and context updates now use the selected Region
read port. An explicit region or country requires the port before Cart writes;
a cart with explicit currency and no regional selector still needs no Region.
The Cart owner continues to resolve tax policy inside its write transaction.

REST and GraphQL shipping-option discovery resolve the cart's saved regional
context or the standalone filter through the host-selected Region port before
querying Fulfillment. A cart's context takes precedence over filter overrides.
Requests without a regional selector still work without Region.

Staged and journaled checkout now obtain availability and identity-based
reservation, adoption, and compensation from one embedded Inventory binding.
The storefront uses the server-composed embedded provider. A future independent owner must
replace the binding as a unit and retain the provider across recovery, rather
than replacing the availability read alone.

A retry at `cart_locked` reuses an already committed order plan before
attempting reservations again. Commerce verifies the saved Cart snapshot and
plan payload hashes, without repeating live Product, Inventory, or Region
preflight. A read outage remains retryable; a conflicting plan needs
reconciliation, not automatic compensation. This does not yet enable switching
the Inventory owner across attempts.

New durable plans record `inventory_owner = "inventory.embedded"` as part of
the plan hash. Before resuming reservation, adopting stock, or running
compensation, checkout rejects plans that name another or invalid owner.
Already-saved plans without the field belonged to the only available owner,
embedded Inventory, and are read without rewriting their hash. Server selection
of an independent Inventory owner remains disabled.

The mounted checkout and administrative compensation/sweep receive the same
embedded Inventory binding from server composition. Missing composition
fails before checkout writes; mounted paths do not build a fallback on demand.
The binding remains embedded because its durable owner ID must also cover order
lifecycle and recovery.

If the embedded Inventory binding is missing, a storefront retry may still
read a completed checkout using the same admitted Cart, normalized request
hash, and idempotency key. It reads the completed projections without invoking
the write pipeline, settling payment again, or opening a new journal entry.
New and incomplete operations still require the Inventory binding.


## Region and Tax owner selection — 2026-12-24

CodeGraph and the mounted/legacy checkout source trace found Region runtime
reexports, detached GraphQL pricing and Cart provider construction, journaled
checkout rebuilding Region, and the native Fulfillment shipping-only constructor
reconstructing both Region transaction policy and Tax. The legacy checkout
source is included by the mounted wrapper, not dead code.

Commerce now imports `rustok-region-ports` and `rustok-tax-ports` only; full
owners are development fixtures. Region read selection uses the authoritative
optional host slot and the mounted/schema-selected reader; detached GraphQL may
supply an explicit reader or Cart runtime, never an implicit native Region/Tax
owner. The journaled checkout retains the reader from the caller's CheckoutService.
Native Fulfillment checkout uses the same full Cart runtime as mounted commerce
rather than rebuilding policy/calculation participants from a shipping-only read
port. Native Cart and Region transport readers respect the same optional binding;
there is no GraphQL schema or UI capability change.

Host composition retains the server's explicit/default native Region baseline
but does not cache a host-specific override into global state. Explicit absence
of Region read, native transaction policy or Tax does not revive a stale provider.
Cart continues to borrow the original write transaction through its selected
Region tax-policy adapter. Commerce bounds the wait for selected Region reads
and list operations at three seconds, retaining typed retryable timeout and
existing tenant/identity/currency checks. Unscoped operations and a reusable
payment collection do not require a fresh optional Region read.


Local verification: 635 successful scoped Rust tests across Commerce, Cart,
Region and Tax (389 Commerce library, 40 Cart, 8 Region, 17 Tax, 9 context,
35 checkout, 87 GraphQL parity, 48 mounted owner failure contracts, one payment
and one PostgreSQL 16.13 checkout compensation rollback/replay). Tests specifically
exercise the exact retained journaled Region reader, native checkout's selected
Cart Region transaction and Tax providers, explicit None over a stale legacy
reader, deadline refusal, foreign owner refusal before mutation/payment, and
unscoped/reuse behavior. The four stale mounted buyer fixtures were updated to
supply the actual seeded effective module policy, without weakening production
admission. The test stack was increased for the large async parity suite.

Three unrelated existing failures were reproduced on the retained pre-change
executables: Commerce module metadata still expects mandatory Customer after
the optional-Customer migration; admin GraphQL ship/deliver state conflict and
unknown Shipping Profile message expectation. They are not Region/Tax defects.
The additional PostgreSQL Fulfillment buyer migration test remains ignored.
The normal/build Commerce graph contains neither Region nor Tax owner roots,
and both pure ports graphs exclude SeaORM/SQLx/Core. 12 new source mutation
cases and 28 existing Pricing/owner-selection checks passed; the existing
Region, Cart, native Fulfillment, REST/GraphQL checkout and shipping source
checks passed after refreshing stale assertions to the actual selected path.

The locked default server library and native SSR profile check passed in 14m02s,
including compilation of the two selected server Region/Tax provider test
targets. Those server-specific targets and the separately gated standalone
Region test were not executed in this pass. All verification artifacts stayed
in the main target; Architecture dependency/table, docs and staged remediation
gates passed.


## Channel owner selection — 2026-12-24

The live CodeGraph and source trace of saved Cart channel admission, checkout
Inventory reservation and Order creation, detached Pricing composition, and
Shop route reads identified the last Channel runtime imports in Commerce.
Commerce now consumes existing Channel ports, with Channel root only in dev
fixtures. Fresh scoped CheckoutService calls and staged execution do not
construct a local provider. Mounted/host and detached composition select the
actual active-identity authority; journaled checkout retains the exact reader
selected by its caller. Unscoped checkout requires no Channel capability.
An absent authority refuses before a context/lifecycle write; a context edit
uses a fresh Channel proof and the locked snapshot is rechecked during
materialization. Historical completed/confirmed steps remain replayable as
before. Detached Pricing/Product compatibility composition explicitly receives
the selected PricingChannelRuntime, including the native reference participants;
no local reference factory is selected by Commerce and no transaction is split.

Shop route grammar and constants now belong to Channel ports. The shared pure
tenant-slug grammar lives in rustok-api; rustok-core maps its existing error
contract to the same implementation, retaining the prior length, character
and reserved-name behavior. The Channel runtime reexports the same route helper
for existing owner-local callers and its migrations. Commerce checks the
selected response's exact ordered canonical locales and safe segments, bounds
the wait independently of the provider, and permits legacy tenant settings
only on an affirmative unscoped no-Channels result. No UI behavior or new
transport, storage authority or owner package was introduced.

The merge introduced duplicate identical Tokio dependency keys and feature
entries in Forum, Forum Storefront and Navigation. Removed only the repeated
declarations to restore workspace metadata; Automation/Workflow untouched.

Local verification: 1,275 scoped Rust successes (171 API, 328 Core, 110
Channel/ports, 389 Commerce library, 105 pricing, 87 GraphQL parity, 35
checkout, 48 Fulfillment failure contracts, one Brand contract and one
actual isolated PostgreSQL 16.13 checkout compensation rollback/replay).
The same three unrelated broad failures documented in the Region/Tax pass
persist with identical symptoms; no new test failure. Four other gated
cases remain ignored. The negative Channel admission fixture proves explicit
absence over a valid local provider refuses without Cart mutation, then
recovers under the selected reader. Shop route projection and pure slug
grammar tests passed. Normal/build Commerce graph excludes the Channel root;
base and gRPC-client Channel ports graphs exclude owner/ORM/Core.
16 new source mutation checks and 40 existing contract regression cases,
Channel, native Cart/Fulfillment checkout source gates, architecture/table
and docs gates passed. The locked default server library/native SSR profile
checked successfully in 14m05s. Active and Shop route owner publication use
authoritative optional slots, including existing Blog/Search registration
consumers. The expanded server provider-selection unit regression is authored
but not executed in this pass; no remote or FFA/browser parity claim.
Two unrelated existing Forum source guards still report missing hierarchy/
audience and deployment evidence markers in untouched source files.


## Pricing owner selection — 2026-12-24

CodeGraph traced the residual read/write construction in completely detached
GraphQL schemas and the two detached Product catalog collaborator factories.
The HTTP in-process constructor is a test fixture; mounted GraphQL and native
HTTP already selected Pricing read and write authority independently.

Commerce now imports the existing portable Pricing ports only in normal/build
profiles. Detached schemas must supply PricingReadPort and PricingWritePort
independently using the typed optional schema slot (authoritative explicit
None) or a bare explicitly selected provider for compatibility. A request-level
or schema-local provider cannot override a mounted or host-authoritative
absence. Pricing-only GraphQL selection no longer needs a DatabaseConnection
or transactional event bus to construct a private owner. Detached module
admission retains its existing local tenant policy check.

For local Product compatibility paths, the caller selects the existing
Product-owned transaction-generic Pricing lifecycle participant, using the
canonical native alias. It is passed to both Product read and command runtimes;
Commerce never reconstructs Pricing or the underlying Channel/Region authority.
The participant retains Product's actual borrowed transaction. Missing Pricing
must refuse priced Product creation rather than persist an incomplete Product.
No new public package, schema field, transport or UI redesign is introduced.

Local verification: 668 successful scoped Rust tests (389 Commerce library,
89 GraphQL parity, 105 Pricing, 35 checkout, 48 mounted owner failure cases,
one Brand public-contract case and one actual isolated PostgreSQL 16.13 checkout
compensation rollback/retry). Both new actual detached schema scenarios passed:
missing and explicitly withdrawn selected Pricing over valid local data,
independent read/write authority, mounted host precedence, selected native
Product lifecycle with an initial EUR price and replay without the participant.
Product's existing conservative receipt lease remains reclaimable on unavailable
dependency outcomes; the separate negative keys prove no Product commit rather
than claiming immediate retry of an uncertain receipt. Three previously
reproduced unrelated failures remain unchanged; one other PostgreSQL case is
still gated. No new Rust test failure.

CodeGraph traced 62 symbols across six files. Commerce's normal/build graph
excludes the Pricing owner root even transitively, and base/gRPC-client Pricing
ports contain no ORM, Core or Product/Pricing owner runtime. 69 source
regression cases (13 new, 16 Channel, 12 Region/Tax and 28 Product/Pricing
identity) passed. Pricing query and Cart diagnostic source guards now agree
with the actually mounted query shim; architecture/table/docs gates passed.
The broad commerce-domain runtime smoke still reports pre-existing Inventory
invocation-trace operation drift in unchanged evidence; no execution claim
for that check. Locked default server/native SSR compilation passed (3m45s).


## Storefront language selection — 2026-12-26

Commerce receives the host's `StorefrontLanguages` through HTTP, GraphQL,
native Cart and checkout. The journal retains the selected provider.
The host verifies active identity before reading the current policy.
Commerce validates the language snapshot and handles the legacy empty
revision-zero policy. Existing payment reuse stays independent of fresh
language resolution. Commerce declares no Tenant package or lifecycle edge.
See [the language contract](tenant-locale-owner-cutover.md).

Shop-route compatibility only reads settings after affirmative no-Channels
confirmation; it selects the existing static module settings control-plane
reader, respecting disabled intent and explicit withdrawal. It cannot read
tenant_modules locally or substitute default routes on unavailable settings.
No new transport or UI behavior change is claimed.

### Evidence for the previous provider pair (2026-12-24)

Strict Tenant ports layout passed. The reviewed inventory is 24/31 strict FBA,
67 portable links and 51 runtime links. CodeGraph traced 81 symbols across
eight files. Normal/build Commerce graph excludes Tenant even transitively;
the Tenant ports graph excludes Core, ORM and runtime. 85 source regression
cases passed (16 new plus 69 preceding contract cases); Tenant FBA metadata,
Tenant locale, native Cart context, shared HTTP and staged owner-context source
guards, full dependency/table and docs gates passed.

Local verification: 737 successful scoped Rust tests: 389 Commerce library,
11 context, 35 checkout, 89 GraphQL parity, 48 mounted owner failure contracts,
105 pricing, two Commerce integration, two remote Product consumer, one Brand,
54 Tenant owner (23 library, 31 integration) and one actual isolated PostgreSQL
16.13 checkout rollback/retry. The same three previous unrelated broad cases
fail with unchanged symptoms; two other gated Rust cases remain ignored.
The selected Tenant withdrawal test denies fresh address/payment work before
Region/Payment invocation and retains the historical collection. Both selected
Tenant calls are bounded at three seconds; the context tests retain identity,
activity and unique canonical locale validation. The selected module settings
reader never falls back to a locally valid settings row; explicit disable and
owner-confirmed no row retain their established route semantics. The direct
legacy context edit validates Tenant before write; planning retains typed
Tenant failure classification and the existing persisted-plan replay.
The broad pre-existing CC-07 source guard still expects an obsolete canonical-host validation marker in the untouched tenant resolution source. Locked default server/native SSR and migrated schema smoke target compilation passed (17m29s). The changed migration smoke target was compiled, not executed separately.


### Commerce → Product catalog selection (CodeGraph residual audit, phase 1)

The CodeGraph sweep (61 symbols across eight files before cutover, 94 in the subsequent selection/transaction sweep) traced detached catalog construction through GraphQL
read/command/schema selectors and embedded Inventory references. Catalog
read, command, schema read/write, storefront list/detail, and HTTP read
capabilities now use the portable Product ports directly. Optional selected
slots (including explicit absence) are authoritative over bare typed ports;
concrete owner runtime objects are not a consumer-side fallback. The server
composition root preserves explicit selection and suppresses ports for disabled
Product. Standalone raw-schema fixtures explicitly install complete owner
adapters, including any Pricing and Inventory participants needed by Product
writes. Journaled checkout receives the exact Product catalog and Inventory
availability capabilities selected by its legacy checkout composition, and
receives the separately selected Inventory reservation identity port explicitly.
The portable Product crate owns query parsing, channel visibility, DTOs, safe Inventory refusal
presentation and optional bounded media presentation, with owner compatibility
re-exports. These declarations do not imply a remote transaction transport.

Runtime coupling **remains** in the two native Inventory reference constructors
in `services/context.rs`. The next phase will transfer their compensation,
return-restock and shipment callers to explicitly selected transaction
capabilities, preserving the caller's transaction and stock provenance.
Commerce's inventory row stays Partial with a direct Product root import.
The remaining native production callers are cancellation's
`verify_checkout_adoptions_in_tx`, `release_compensating_checkout_in_tx` and
`release_adopted_checkout_in_tx`; return completion's `in_process_return_restock_port`;
and shipment's `InventoryShipmentRuntime::in_process` selection. Move their
transaction reference to explicit host composition, never an independent
transaction or local fallback. The read-reference helper is fixture-only in
the current caller inventory and should leave production with this residual.
Verification: 1,087 successful scoped Rust tests (389 Commerce library, one
Brand, 35 checkout, 11 context, 48 mounted owner failure contracts, 89 GraphQL
parity, 105 Pricing, two remote Product consumers, 332 Product library,
74 Product ports and one isolated PostgreSQL 16.13 checkout rollback/retry).
The three previously reproduced unrelated Commerce cases fail with unchanged
symptoms; three other gated cases remain ignored. The raw GraphQL case proves
selected Product command/reader admission, explicit withdrawal, initial Pricing
write, rollback with missing Pricing, and exact successful receipt replay.
117 scoped source regressions, CodeGraph, architecture/table/docs and three
Product ports normal/build profiles (base, gRPC client, presentation) passed.
The independent server selection regression is authored but not run. Locked
default server/native SSR check passed (8m52s) after restoring the three
previously declared Tokio feature entries lost during the concurrent merge:
Forum server, Forum Storefront SSR and Navigation server. No domain behavior
or Automation/Workflow code changed.

### Commerce → Product native Inventory transaction cutover (phase 2)

CodeGraph traced 31 symbols across seven files, including 69 call sites of the
old native transaction-reference helper (production and fixtures). The selected
`InventoryProductAvailabilityRuntime` now carries the Product-owned transaction
capability into Commerce's local Order cancellation/compensation effect, return
completion and shipment preparation/movement. The native owner still receives
the caller's borrowed transaction; no new transaction, local Product fallback,
or fabricated identity proof is introduced. Incomplete legacy cancellation
retains the existing schema path. Missing native proof for tracked completed
checkout cancellation and fresh tracked return restock is refused before
fulfillment/payment or refund/order-change effects; SKU-less and financial-only
paths do not acquire a new dependency. Shipment preparation still runs before
Fulfillment's write transaction, and movement uses the same selected Inventory
binding inside that transaction.

Host selection is authoritative: explicit optional withdrawal supersedes legacy
bare input; independently selected Product readers cannot inherit a local
transaction capability from an unrelated Product catalog runtime. Explicitly
selected native references remain possible; no synthesized Order compensation
owner is cached across host compositions. The selected reference is kept in
mounted GraphQL/HTTP data and raw GraphQL takes only explicitly bound input.
Product runtime remains a development fixture; the Commerce normal/build Cargo
graph excludes it even transitively. Commerce still imports Inventory runtime
for native owner orchestration; no independent remote transaction transport is
claimed. The reviewed dependency inventory decreases from 51 to 50 runtime
pairs, with 67 portable links unchanged.

Verification: locked Commerce library and all integration test targets checked
(7m27s). The grouped run passed 934 scoped Rust cases: 390 library, 123 catalog,
35 checkout, 48 mounted owner failure, 90 GraphQL parity, 80 Inventory service,
8 Order cancellation, 43 Order/Inventory reservation, 8 returns bridge,
105 Pricing, two remote Product consumers, and two Storefront returns.
The two Storefront returns fixtures were stale: they now supply the authenticated
request actor, selected Customer and effective module-policy authority. The
foreign-customer rejection test remains intact. The three previously reproduced
unrelated Commerce cases fail unchanged.
Four actual isolated PostgreSQL 16.13 cases passed: checkout compensation
rollback/retry, checkout cancellation schema fence, shipment/return overlap
in both orders, and deferred restock commit refusal/exact replay. Total 938
successful Rust cases; one unrelated buyer migration case remains ignored.
144 scoped source regressions, table/dependency/docs checks and 24/31 reviewed
strict FBA layouts passed. Both standard and marketplace-financial normal/build
Commerce graphs exclude Product runtime even transitively. Final full CodeGraph
refresh was stopped to avoid memory contention during the grouped build; the
initial graph and current source/Cargo inventory provide the boundary evidence. Locked default server/native
SSR check passed (3m15s); the authored host selection regression itself was not
executed.


## Selected Channel locale before storefront pricing (2027-01-01)

The Channel-owned language ADR supersedes the previous Tenant language adapter.
StoreContextService now accepts the exact operation Channel selector
or a detached explicit locale. HTTP/GraphQL/native creation passes the
admitted request Channel; existing Cart shipping, context, payment and price
planning consume the saved selector. Omitted locale retains saved effective
language; explicit null resets to the selected default and carries the
observation revision into Cart's original transaction. Cart refuses a
stale revision or changed default before pricing or shipping state changes.
Existing Payment reuse and prepared checkout retain historical evidence.
The host no longer publishes a Tenant storefront language binding.
See the unified FBA plan for verification.
