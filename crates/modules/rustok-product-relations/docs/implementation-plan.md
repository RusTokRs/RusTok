---
id: doc://crates/modules/rustok-product-relations/docs/implementation-plan.md
kind: module_implementation_plan
language: en
status: active
owners:
  - rustok-product-relations
last_reviewed: 2026-10-17
---

# `rustok-product-relations` implementation plan

The Next.js `@rustok/product-relations-admin` owner package mounts `/dashboard/product-relations`
and contributes its own menu entry. The Product editor consumes its public
APIs and reusable controls only under the effective module policy. This
ownership cutover does not certify browser parity.

## Portable Relations owner and native Product deletion boundary (2026-12-24)

- Publish the existing Relation identity, type, order and input DTOs, deployed
  receipt-key derivation, bounded read/recommendation and receipt-only command
  contracts in `rustok-product-relations-ports`. Keep the native storage and
  persisted receipt implementation in Relations. The existing native SDK
  remains a compatibility entry point.
- Mounted Commerce backend selects host Relations read/write capability; a
  missing optional slot is authoritative. The selected owner uses Product
  visibility and optional Pricing readers; Commerce neither fetches local
  relation storage nor builds a local owner on failure. Detached schemas also
  require an explicitly supplied public capability; Commerce no longer imports
  the Relations runtime. Existing GraphQL schema is unchanged.
- Native composite FKs on both endpoints remain the owner-approved atomic
  cleanup when Product deletes a source or target. Target deletion can leave
  a sparse persisted sort key in a surviving group. Public list, reverse,
  exact and metadata-update projections expose the dense ordinal in the
  full source/type group, not the raw storage key. Ordered mutations continue
  to compact the group under the selected source lock. This avoids inverse
  Product locks or writes on reads and preserves the same receipt identity
  and original committed response on replay.
- The existing Relations ADR names accepted lifecycle events, but their
  registry/producers and serving subscribers are not implemented. No new
  event family or imaginary subscriber is added by this native cutover.
  There is no current materialized Relations/Bundle serving cache; Related
  cards read actual edges and selected Product visibility on each request.
  Future independent stores or adopted lifecycle event consumers require
  explicit owner contracts and separate evidence.
- Strict Relations layout passed; locked Cargo inventory reviewed slice
  now 28 ports packages, 62 public / 58 runtime owner pairs (Commerce removes
  its Relations runtime import). The portable normal/build tree
  excludes Relations/Product/Pricing runtime, Core and database drivers.
  Owner verification: 11 library, 10 SQLite service and 2 pure DTO tests
  passed, including actual native target FK cascade and dense read/reverse/exact
  ordering, receipt replay after cascade, key conflict and metadata/reorder.
  One existing disposable PostgreSQL recommendations test remains ignored.
  52 negative source/receipt-contract tests passed. Actual mounted Commerce
  GraphQL regression (no local database) passed list, recommendations and
  receipt-keyed write through the selected provider, including explicit
  absence despite a bare override. Together 24 scoped Rust tests passed.
  Final removal of the explicit detached native factory/root dependency
  leaves mounted behavior unchanged; Commerce normal/build tree now
  excludes Relations runtime. Final locked offline default server/native SSR
  check passed (3m 54s), including Commerce and Relations owner composition.
  No remote, PostgreSQL or browser execution claim.

## Scope

Product relations, merchandising associations (cross-sells, up-sells, related, accessories, alternatives), and deterministic reordering.

## Current state

- Native migrations create `product_relations`, enforce tenant-scoped Product foreign keys, and compact/enforce unique non-negative relation positions.
- `ProductRelationsPort` and `ProductRelationService` provide tenant isolation, Product locking, relation validation, and complete-order normalization.
- Receipt-bound create, update, delete, and reorder commands complete their stored response in the same transaction; plain port mutators are not external ingress.
- GraphQL surface is exposed through `rustok-commerce` (`productRelations`, `addProductRelation`, `removeProductRelation`, `reorderProductRelations`), with a required idempotency key on every mutation.
- Dedicated Leptos FFA admin package `rustok-product-relations-admin` provides native server functions and a parallel GraphQL contract.
- The SQLite fixture provisions the Product lock table required by normal CRUD paths.
- Product Relation lifecycle outbox events are not implemented.
- Recommendation Pricing quote declarations and DTOs now come directly from `rustok-pricing-ports`; Product Relations has no normal/build foreign owner-runtime imports. Comparison scope uses the platform canonical money utility and the selected Pricing owner decides the prices.

## FFA/FBA status

- FFA status: `in_progress`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`

## Local work phases

The package root exports the implemented `ProductRelationsAdmin` route and
`ProductRelationsPanel` embedding surface. Native adapters use the canonical
owner `ProductRelationService`. Host compilation remains a separate gate from
the bounded SQLite tests and full native/GraphQL runtime parity.

1. **Phase 1 (Complete)**: Domain entity, migrations, service, port contracts, Product-lock-aware SQLite test suite, and durable positional invariant.
2. **Phase 2 (Complete)**: Platform registration in `modules.toml`, `apps/server`, and `docs/modules/registry.md`.
3. **Phase 3 (Complete)**: GraphQL layer in `rustok-commerce` and UI panel in `rustok-product-admin`.
4. **Phase 4**: Automated relation rules (for example category-based relations and accepted recommendation integrations).
5. **Future event-contract phase**: Define and accept Product Relation lifecycle events in the shared `rustok-events` registry before adding transactional outbox publication.

## Release and Data Rollback Readiness

- Runtime kind: Optional
- Rollback unit: Component
- Data boundary owner: `product_relations`
- Native migrations: `m20260914_000001_create_product_relations`, `m20260921_000002_enforce_product_foreign_keys`, `m20261017_000003_enforce_relation_positions`, `m20261017_000005_remove_redundant_product_tenant_key` (rebinds the Relation FKs to the canonical Product tenant key before removing the historical duplicate key).
- Supported migration policy: ExpandContract
- Predecessor standby strategy: Hot-Standby Slot
- Rollback eligibility: AutomaticSingleAttempt
- Recovery invariants: tenant-coupled Product references, no self-relations, unique pair per relation type, contiguous unique position per source/type group, zero orphan records

## Invariants

- Tenant isolation: every relation query and mutation requires a non-nil `tenant_id`.
- No self-relations: `product_id != related_product_id`.
- Pair uniqueness: a source Product, target Product, and relation type can occur only once per tenant.
- Ordering: positions are non-negative and unique per `(tenant_id, product_id, relation_type)`; create, move, delete, and reorder normalize the complete group.
- Reorder completeness: a reorder request contains every relation in the selected group exactly once.
- Receipt integrity: each completed Relation write stores its actual response in the same transaction as the state transition; terminal domain errors replay for the same key.
- Event status: no lifecycle outbox event is claimed until a shared event-contract design is accepted.

## Verification

- `cargo test -p rustok-product-relations`: Unit test suite (self-relation rejection, Product references, uniqueness, CRUD, position movement, deletion compaction, and complete reorder validation).
- `cargo test -p rustok-commerce --test graphql_surface_regression`: GraphQL regression tests.
- `cargo test -p rustok-product-relations-admin`: UI core and view-model tests.
- `cargo xtask validate-manifest`: Workspace manifest and central registry consistency.
- `cargo xtask module validate product_relations`: Contract validation.

## Change rules

- Any schema modification requires an ExpandContract migration script.
- Transport additions must preserve parallel GraphQL and native server function parity.
- Admin UI changes must update both English and Russian locale resources synchronously.


### Product structural reference cutover (2026-12-23)

The selected pure Product port supplies the source Product lock (PostgreSQL
NO KEY UPDATE) and nonlocking target proof under the same borrowed transaction.
The relation owner reloads after the source lock, retaining current reorder,
receipt and deletion semantics. No Product runtime or raw Product SQL remains
in Relations. Storefront Product reads use pure DTOs; Pricing quote declaration
and native FK-cascade lifecycle reconciliation remain separate.
