# rustok-distribution documentation

The compiled settings inventory validates schemas with
[`rustok-settings`](../../../libs/rustok-settings/docs/README.md) before
including them in the composition digest. A package that declares an empty
schema and a registered module whose package evidence is unavailable have
distinct outcomes. `registered_module_settings_schema` resolves one module
from the supplied running registry for ordinary settings edits, reviewed
edits and lifecycle commands. It uses the same package identity and schema
checks as the installer inventory.

## Provider binding

Distribution selects providers, registers approved adapters and preserves
build identity. The [contract-first target](../../../../docs/architecture/overview.md#two-ways-to-extend-the-platform)
allows reviewed selection and [generated native composition](../src/generation.rs).
A supplier joining an existing published slot should need no new handwritten
branch here. [Current bindings](../src/lib.rs) still include specialized
integrations. Track their migration in the [owner queue](../../../../docs/modules/module-presets-plan.md#89-distribution-owner-port-migration).
Preserve owner-published SQL and co-located transaction guarantees.

## Native Cart dependency composition

`mod-cart` selects Tax, Region and Fulfillment through their respective module features. Tax has an ordinary optional registry identity and no migrations; it is not registered when its feature is absent. The native package/registry graph is distinct from individual physical/digital checkout rules. Source regressions remain unrun.

## Optional registry selection

Social Graph is registered only under `mod-social_graph`, which `mod-profiles` and the matching server feature select. `mod-flex` owns the direct optional Flex dependency and registration; `mod-docs` selects it. `mod-forum` includes its declared Media dependency, not Page Builder. The optional builder integration remains governed by the Forum consumer contract. These changes do not eliminate all transitive domain or host dependencies: Flex and other owners can still be linked by their consumers. Feature-specific registry regressions are authored, not executed.

## Scope

This support crate is the selected-distribution module registry owner. It has
no UI surface and no FFA/FBA boundary of its own.

`build_runtime_extensions(...)` combines module-owned contributions with
explicitly selected cross-module bridges. The `ai-translation` feature is a
composition feature, not a module slug: it requires `mod-ai` and
`mod-translation` and publishes a Translation-owned lazy factory without
placing AI/Translation imports in the server host. The production server
profile selects this bridge only when AI is present in the deployment manifest.
Translation is registered unconditionally as Core; its existing feature enables
runtime work support, independently of whether the optional AI bridge is selected. Composition evidence verifies the fail-closed
deployment state: without the result keyring, the factory resolves to no
machine provider and manual Translation workflows remain available.

For the filtered catalog list, [Distribution binds Direct](../src/product_index/storefront_query_graph_direct.rs)
to the selected Product owner. The [M9 live join comparison](../../rustok-index/docs/implementation-plan.md#shared-postgresql-joins)
requires owner-published SQL, one approved PostgreSQL snapshot and isolated
tests. The existing Product replay, Inventory and Pricing bridges do not
authorize a second serving path.

The localized PostgreSQL Product axis read and the canonical Index assignment
relation use different query shapes. The opt-in fixture
[`postgres_product_search_axis_assignments_match_index_in_one_snapshot`](../tests/product_linked_target_availability_equivalence_postgres.rs)
compares their exact SKU/axis/option tuples in a held read snapshot and a fresh
snapshot after a concurrent SKU option change. It also checks the requested and
fallback labels. On 2026-12-19 the maintainer ran this fixture on isolated
PostgreSQL 16.13 at [tested `main` (`eb5f65df87`)](https://github.com/RusTokRs/RusTok/commit/eb5f65df87fcd10a9f0ceccc3d5b374766c6b375); it exited 0.
The fixture does not measure storefront latency or establish parity across
separate databases.

```sh
RUSTOK_INDEX_TEST_DATABASE_URL='<disposable PostgreSQL URL>' \
  cargo test --locked -p rustok-distribution --features mod-pricing,mod-inventory,mod-region \
  --test product_linked_target_availability_equivalence_postgres \
  postgres_product_search_axis_assignments_match_index_in_one_snapshot -- --ignored --exact
```

The `mod-product` profile builds the in-process Product Taxonomy adapter.
When the registry includes both Groups and Taxonomy, the distribution publishes
the Groups Taxonomy factory in the shared runtime extensions. Both native
adapters delegate to Taxonomy owner methods, including when the caller supplies
its transaction. A host may supply an explicit Groups provider in its runtime.

`composition_identity()` publishes a canonical hash of the selected module
registry. Trusted CLI and HTTP hosts bind this identity into the installer
topology before preflight and apply, rather than accepting a host-local or
manually entered distribution label. Distributed role deployment is still
pending the trusted owner-admission resolver and desired/observed rollout
adapter. Installer apply uses one exact bundle request and one receipt with
per-role observations; it never creates per-role release heads through
`rustok-build`.

`generate_static_distribution()` accepts only a complete running owner claim
that passes `ModuleStaticDistributionWorkItem::validate()`. It emits three
deterministic build-time outputs: a Cargo `[dependencies]` fragment using generated
aliases and fixed materialization paths, the Rust registry source that registers
the reviewed native entry types, and a canonical JSON manifest. Cargo paths are
relative to the generated distribution manifest; the worker's materialization
paths remain relative to the workspace root. The output
digest binds every immutable manifest field, output destination, and exact
generated Cargo/Rust byte sequence. The generator never writes the repository or runs
Cargo. A CI executor must apply the files only inside the digest-pinned
materialized platform workspace.

`rustok-static-distribution-worker` is the separate process that stages these
outputs into an immutable job bundle. Its fixed deployment launcher, rather
than this crate or the control plane, owns CAS materialization, Cargo execution,
tests, signing, evidence publication, and the bound terminal receipt.

## Verification

- `cargo check -p rustok-distribution --no-default-features`
- `cargo check -p rustok-server --no-default-features`
- `cargo test -p rustok-distribution --no-default-features --features ai-translation selected_ai_translation_bridge_publishes_factory_and_stays_optional_without_keyring`
- `node scripts/verify/verify-api-surface-contract.mjs`
- `node scripts/verify/verify-ai-translation-boundary.mjs`

Run the checks for the selected features. See the [embedded command result](../../../../docs/research/fluid-backend-architecture-unified-plan.md#first-command-through-the-selected-provider)
for the tested Digital Keys and Accounting profile.

## Digital Keys document posting

With both Digital Keys and Accounting selected, `build_runtime_extensions`
binds the [Accounting document posting provider](../../rustok-accounting/ports/README.md)
to Digital Keys. Digital Keys maps receipt and issue operations to the owner
request. Accounting resolves the tenant rule and commits the journal. See the
[migration queue](../../../../docs/modules/module-presets-plan.md#89-distribution-owner-port-migration).

## Related documents

- [Selected Inventory → generic Index consumption](./inventory-index.md)

## Embedded Order status for AI

[The binding](../src/ai_order.rs) uses Modules policy, the serving snapshot,
tenant settings and persisted RBAC before calling the Order reader.
[SQLite tests](../src/ai_order_tests.rs) exercise the real extension builder.
Run `cargo test --locked -p rustok-distribution --features mod-ai,mod-order --lib ai_order`.
Installed pairs require the [reviewed transition](../../../../docs/modules/module-presets-plan.md#87-cutover-checklist-for-each-pair).

## AI bindings for Blog, Product and Media

Distribution publishes the existing AI factory when the two owner features
and registry entries are present. The [admission code](../src/ai_integration.rs)
checks effective owners, active profile defaults, saved AI settings and
current caller grants. The [Blog binding](../src/ai_blog.rs) calls the Blog editorial draft port. Blog
owns draft checks, document conversion, revisions and receipts. The [Product binding](../src/ai_product.rs)
uses the host-selected Product port profiles and restricts writes to localized
copy. The [Media binding](../src/ai_media.rs) calls the Media localized import port.
Media commits the upload and its recovery receipt together. Run the [verification commands](../../../../docs/modules/module-presets-plan.md#remaining-ai-pair-conversions).


The independent Product/Index PostgreSQL display-tag federation and
standalone Variant replay scenarios use a single exclusive two-database
supervisor; partial acquisition cannot delete a foreign colliding database.
Federation preserves its independent single-session pools and abort-on-drop
gRPC server; standalone replay registers the direct Product process before
readiness. The scoped Test utilities workflow executes the exact in-process
gRPC federation case and compiles the replay harness. Live separate-process
Variant replay remains maintainer evidence.


The ignored Inventory owner baseline/replay and channel projection lifecycle
uses two exclusively owned databases in one group. The source preserves its
generated schema and one-session connection; separate lock contenders use
registered independent pools on that database, and the destination is
provisioned only in the owned Index database. The scoped CI compiles this
combined owner harness without running the heavy lifecycle scenario.


The independent Commerce/Index comparison now also owns the two physical
databases as one exclusive group. Its generated Index schema, named
single-session migration/work/source/mutation/query/writer connections,
and fresh query runtime are registered on the Index fixture, and optional
Marketplace lock contenders are registered on the Commerce fixture. Existing
schema-only comparison tests retain their external-database contract. The
targeted CI checks the standalone comparison with Inventory, Pricing,
Region and Marketplace Listing features enabled; heavy comparison execution
remains manual.
