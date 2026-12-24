---
id: doc://crates/modules/rustok-product-bundles/docs/implementation-plan.md
kind: module_implementation_plan
language: en
status: active
owners:
  - rustok-product-bundles
last_reviewed: 2026-10-17
---

# `rustok-product-bundles` implementation plan

The Next.js `@rustok/product-bundles-admin` owner package mounts `/dashboard/bundles`
and contributes its own menu entry. The Product editor consumes its public
APIs and reusable controls only under the effective module policy. This
ownership cutover does not certify browser parity.

## Scope

Product bundles, kits, configurable sets, item compositions, and package discounts.

## Current state

- Module schema, entities, service, port, migrations, and SQLite coverage exist.
- Backend Commerce readers and all five durable commands now select the portable [Bundle contracts](../ports/src/lib.rs); direct owner-runtime import is removed. No UI/GraphQL schema changes. 26 scoped Rust tests passed (including mounted Bundle/Relations providers and native SQLite cascade/replay), four pre-existing PostgreSQL tests ignored without a disposable database. 54 source mutation checks, strict layout and pure Cargo graph passed. Locked default server (including SSR) and Commerce GraphQL parity target compiled after both merges; no remote or browser execution claim.
- The persistence model couples Bundle owners and component items to tenant-scoped Product and Variant records; a selected item Variant must belong to its selected item Product.
- `bundle_product_id` is a zero-or-one owner association per Product; it is not a reverse component-membership lookup. Deleting an owner Product cascades to its owned Bundle and Bundle children.
- All Bundle mutations use durable idempotency receipts at supported command ingress points.
- Dedicated UI package `rustok-product-bundles-admin` exists under the FFA/FBA architecture.
- Platform registration exists in `modules.toml` and server/admin applications.
- Bundle lifecycle outbox events are not implemented.

## FFA/FBA status

- FFA status: `in_progress`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`

## Local work phases

The canonical admin root is `ProductBundlesAdmin`, exported from the package
root for manifest-generated host composition. There is no alternate root alias.
The local readiness block matches the central board; host compilation alone
does not prove transport or runtime parity.

1. **Phase 1**: Domain entities (`product_bundles`, `product_bundle_translations`, `product_bundle_items`), migrations, service, receipt-bound port commands, and SQLite test suite.
2. **Phase 2**: Dedicated admin UI package `rustok-product-bundles-admin` with FFA/FBA architecture (`model.rs`, `core.rs`, `transport.rs`, `ui/leptos.rs`, bilingual locales).
3. **Phase 3**: GraphQL layer in `rustok-commerce` and regression tests.
4. **Phase 4**: Platform registration in `modules.toml`, `apps/server`, `apps/admin`, and central documentation maps.
5. **Future event-contract phase**: Define and accept Bundle lifecycle events in the shared `rustok-events` contract before adding transactional outbox publication. This includes registered event variants, schemas, canonical validation, and digest updates.

## Release and Data Rollback Readiness

- Runtime kind: Optional
- Rollback unit: Component
- Data boundary owner: `product_bundles`
- Native migrations: `m20260916_000001_create_bundles`,
  `m20261017_000002_normalize_bundle_translation_locales`,
  `m20261017_000004_enforce_bundle_tenant_integrity`
- Supported migration policy: ExpandContract
- Predecessor standby strategy: Hot-Standby Slot
- Rollback eligibility: AutomaticSingleAttempt; `m20261017_000004_enforce_bundle_tenant_integrity` reverses transactionally for a one-step rollback, while invalid legacy data fails closed before any replacement.
- Recovery invariants: tenant-coupled references, Variant-to-selected-Product linkage, unique slug per tenant, at most one owned Bundle per Product, valid item positions and quantities, zero orphan records

## Invariants

- Tenant isolation: every Bundle query and mutation requires a non-nil `tenant_id`.
- Unique slug: each Bundle slug must be unique within its tenant.
- Owner cardinality: a Product can own at most one Bundle; component membership remains many-to-many in effect through item rows.
- Item integrity: quantity is at least one, position is non-negative and unique within a Bundle (sparse positions remain valid after component Product or Variant FK cascade), discount rate is in the inclusive range zero to one, and any selected Variant belongs to the selected Product.
- Translation integrity: translation locales use the shared canonical locale tag, normalized-locale duplicates are rejected, names are nonblank and fit the storage bound, and locale storage supports the platform's 32-character canonical tag width.
- Receipt integrity: a completed Bundle mutation persists its response in the same transaction as the state transition; a database unique-claim race is classified as a terminal conflict and replayed consistently.
- Event status: no Bundle lifecycle outbox event is claimed until a shared event-contract design is accepted.

## Verification

- `cargo test -p rustok-product-bundles`: Unit test suite (CRUD, ownership, slug uniqueness, translations, items management, and input validation).
- `cargo test -p rustok-product-bundles-admin --features ssr`: UI package tests.
- `cargo xtask validate-manifest`: Workspace manifest and central registry consistency.
- `cargo xtask module validate product_bundles`: Module contract validation.


### Product structural reference cutover (2026-12-23)

Plain and receipt-bound writes share the selected Product structural contract
for new owner/component references, rather than Product runtime SQL helpers.
The proof is borrowed in the Bundle transaction, and the existing native
composite FKs continue to reject concurrent deletion or wrong SKU parent.
Bundle read/delete/remove needs no Product proof when it creates no links.
Completed receipts replay without the owner. Legacy FK-cascade projection/
aggregate lifecycle reconciliation remains separate.
