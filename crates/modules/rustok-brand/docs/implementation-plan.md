---
id: doc://crates/modules/rustok-brand/docs/implementation-plan.md
kind: module_implementation_plan
language: en
status: active
owners:
  - rustok-brand
last_reviewed: 2026-11-04
---

# `rustok-brand` implementation plan

The Next.js `@rustok/brand-admin` owner package mounts `/dashboard/brands`
and contributes its own menu entry. The Product editor consumes its public
APIs and reusable controls only under the effective module policy. This
ownership cutover does not certify browser parity.

## Scope

Brand catalog, manufacturers, media presentation, and product associations.

## Current state

- Module structure, entity schema, migrations, service, and port created.
- The [file map](README.md#file-map) follows the native layout for the persisted
  backend slice. The SQLite suite applies the shipped owner migrations.
- The same localized owner and migration lifecycle scenario runs on a disposable
  PostgreSQL schema when requested explicitly.
- Platform registration in `modules.toml`, `docs/modules/registry.md`, and distribution crates.

## FFA/FBA status

- FFA status: `in_progress`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`

## Local work phases

1. **Phase 1 (Complete)**: Domain entities (`brands`, `brand_translations`, `brand_products`), migration, service, port contracts, and SQLite test suite.
2. **Phase 2 (Complete)**: Platform registration in `modules.toml`, `apps/server`, `rustok-distribution`, and central registry.
3. **Phase 3**: Finish and verify GraphQL/native parity and both admin clients. Commerce GraphQL and Leptos native adapters already exist. The native lint still reports admin transport/test placement and a missing Next.js package binding.
4. **Phase 4**: SEO target registration and storefront brand landing pages (`/brands/:slug`).

## Commerce selected public Brand boundary (2026-12-24)

The existing [Brand ports package](../ports/README.md) now contains the seven
catalog read capabilities and three receipt-bound writes. Commerce selected
provider slots cover three storefront paths and six other query paths; no
normal/build dependency on Brand runtime remains. Brand logo validation and
DTOs are single canonical declarations. The host selects optional owner reads
and writes (explicit absent slots are authoritative), Media authority and
transactional event publication. Detached Commerce Product reference writes
require explicit native binding rather than constructing Brand.

The owner transaction atomically commits Brand, the lifecycle outbox and the
shared owner-operation receipt. Admission precedes current owner/Media checks,
so a completed create/update/delete replays even after deletion. A terminal
failure is recorded only after awaited rollback; unknown outcomes remain
retryable using the same key. Existing same-owner native calls share the
transaction implementation but do not claim receipt-based retries. GraphQL's
optional key maintains backward compatibility; keyless callers receive one
invocation key, not cross-request replay. No storefront/SSR client cutover or
remote transport claimed. Executed 25 scoped Rust tests (including the
actual selected Commerce GraphQL owner against a disconnected Commerce DB,
native Brand receipts and actor-bearing lifecycle events, Product reference
regressions and portable nullable patch framing). The disposable PostgreSQL
16.13 UTF-8 migration cycle ran the same new receipt scenario and native
reference lock conflict; SQLite and PostgreSQL passed. 15 source guard
regressions, Media presentation guard, Commerce storefront read guard, Relations/
Bundles receipt guard, Product fallback guard, strict Brand FBA and the locked
inventory matched. Three broad source guards fail identically against the
pre-change `9462128745` sources (retired Channel denial string, old Payment
port source layout, stale Inventory invocation trace); not Brand regressions.
The initial grouped build also found an orphaned test-only table-creation call
from retired Channel bindings; removed it without changing Channel policy.
Locked default server/SSR `cargo check --lib` passed (8m40s incremental
recheck). The incoming Channel timeout code also needed explicit optional
Tokio dependencies in Forum, Navigation and Forum Storefront SSR; only the
manifests were corrected, no UI behavior changed. The added server composition
unit regression was authored but not executed separately; the selected
Commerce GraphQL integration did execute.

## Release and Data Rollback Readiness

- Runtime kind: Optional
- Rollback unit: Component
- Data boundary owner: `brands`
- Native migrations: `m20260915_000001_create_brands`, `m20261104_000002_create_brand_categories`, `m20261126_000003_drop_brand_products`
- Supported migration policy: ExpandContract
- Predecessor standby strategy: Hot-Standby Slot
- Rollback eligibility: AutomaticSingleAttempt
- Recovery invariants: Monotonic sequence, unique slug per tenant, zero orphan records

## Invariants

- Tenant isolation: every brand query and mutation requires a non-nil `tenant_id`.
- Unique slug: each brand slug must be unique within its tenant.
- Atomic localized writes: the owner saves base rows and translations in one
  transaction. The current command path has no transactional outbox publication.

## Product ownership review

Resolved by [ADR 2026-11-04: Hybrid Brand Catalog and Product Binding](../../../../DECISIONS/2026-11-04-hybrid-brand-catalog-and-product-binding.md) (Phase 4 Contract completed):
- `rustok-product::product_brands` is the sole canonical owner of product-to-brand bindings (`create_product` / `update_product` with `brands`, FK cascade on product deletion).
- `rustok-brand` owns `brands`, `brand_translations`, and `brand_categories`. Product write admission uses [`rustok-brand-ports::BrandReferenceReadPort`](../ports/src/lib.rs), selected at native host composition, and shares the Product transaction. Brand read/directory operations still use the owner runtime trait. Brand create/update/delete publish sealed lifecycle facts atomically. Required BrandDeleted delivery invokes selected native Product cleanup; replays do not repeat Product revisions. External Brand/remote Product lifecycle, existing legacy dangling-link repair and public directory/read cutover remain open.
- Contract migration `m20261126_000003_drop_brand_products` safely backfills any remaining valid `brand_products` rows into `product_brands` (when host tables are present) and drops `brand_products`. Legacy product-binding methods (`get_brand_for_product`, `assign_product_brand`, `unassign_product_brand`) and Commerce GraphQL fallbacks/mutations have been removed.

## Verification

Native lifecycle batch (2026-12-23): 14 Brand integration tests passed,
one PostgreSQL-specific test ignored without its URL. Real Outbox tests
verify creation/update/delete facts, tenant identity, and rollback of each
mutation on missing event writer. The event-family canonical schema tests
(16) and Product binding/lifecycle integration (2) passed in the same run.
BrandDeleted is required delivery; Product's selected native owner consumes
the durable fact idempotently. See the [Product evidence](../../rustok-product/docs/implementation-plan.md#native-brand-lifecycle-and-selected-admin-read-evidence-2026-12-23).


- `cargo test -p rustok-brand --lib --test brand`: crate contract and SQLite
  scenarios against the shipped migration chain. `sqlite_migration_and_owner_behavior`
  checks fresh install, rollback/reinstall in an isolated store, rollback on a
  conflicting localized insert, tenant isolation, and explicit locale writes.
- `cargo test -p rustok-brand --test brand postgres_migration_and_owner_behavior -- --ignored`:
  the same scenario on PostgreSQL. Set `RUSTOK_BRAND_TEST_POSTGRES_URL` to a
  PostgreSQL test database with schema creation permission. The test uses and
  removes a disposable schema. Selecting this test without the URL is an error.
- `cargo test -p rustok-commerce --test graphql_surface_regression`: GraphQL regression tests.
- `cargo xtask validate-manifest`: Workspace manifest and central registry consistency.
- `cargo xtask module lint brand`: validates backend and declared UI. The
  backend slice has no reported layout violations; the admin failures listed
  above remain open independently of the Product ownership review.

On 2026-11-04, against `b163a901a6` with the Brand verification changes applied,
all four crate tests, nine SQLite integration tests, and the explicitly
selected PostgreSQL 16.13 scenario passed. The PostgreSQL run used a fresh
local instance. The Brand library and test binaries were compiled from the
current sources with `rustc` and cached Cargo dependencies while the shared
Cargo target was locked by another build. This records executed owner behavior,
not a clean Cargo or host build.

These are owner-scoped database tests. Host migration ordering and upgrades
from deployed versions, concurrent writes and error mapping, outbox delivery,
and mounted admin parity still need their own evidence. Builder checks do not
apply because Brand declares no Page Builder / Fly contribution.

## Change rules

- Any schema modification requires an ExpandContract migration script.
- Transport additions must preserve parallel GraphQL and native server function parity.
- Admin UI changes must update both English and Russian locale resources synchronously.
