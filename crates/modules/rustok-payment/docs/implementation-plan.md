# `rustok-payment` implementation planning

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
