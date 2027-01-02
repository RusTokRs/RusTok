# Crate API: rustok-distribution

## Public Surface

### Primary Public Functions

- `build_registry`: Assembles compile-time selected module implementations into `ModuleRegistry`.
- `attach_standalone_tenant_reader` supplies the Tenant owner’s `TenantReadFactory` for operational commands and preserves an explicit host binding.
- `attach_standalone_blog_admission` (`mod-blog`): Enriches an operational host with the transaction-bound Blog policy provider, preserving an existing provider and rejecting mismatched composition/package evidence on write.
- `build_runtime_extensions`: Seeds runtime extensions from active modules and registers selected cross-module bridges.
- `composition_identity`: Computes stable deterministic fingerprint (`hash`, `revision`, `modules`) of active distribution.
- `generate_static_distribution`: Generates static distribution manifest and source files for reviewed promotions.

### Public Constants & Types

- `GENERATED_DISTRIBUTION_CARGO_MANIFEST_PATH`: Static cargo manifest path constant (`crates/modules/rustok-distribution/Cargo.toml`).
- `GENERATED_DISTRIBUTION_MANIFEST_PATH`: Static distribution manifest path constant (`.rustok/generated/static-distribution.json`).
- `GENERATED_DISTRIBUTION_REGISTRY_PATH`: Static registry path constant (`crates/modules/rustok-distribution/src/generated_promotions.rs`).
- `CompositionIdentity`: Immutable identity of compiled modules (`revision`, `hash`, `modules`).
- `CompositionModule`: Canonical module metadata in composition (`slug`, `version`, `kind`, `dependencies`).
- `CompositionModuleKind`: Classification of compiled module (`Core`, `Optional`).
- `GeneratedStaticDistributionFiles`: Manifest file collection DTO (`manifest`, `manifest_json`, `cargo_dependencies_toml`, `registry_source`).
- `GeneratedStaticDistributionManifest`: Static distribution metadata representation.
- `GeneratedStaticDistributionSource`: Generated Rust code container and build metadata.
- `StaticDistributionGenerationError`: Errors arising during static distribution code generation (`InvalidWorkItem`, `Serialization`).

## Platform Capability Bindings

- Static compile-time composition root for RusToK host executables. `mod-cart` includes Tax, Region and Fulfillment; `mod-tax` registers an optional stateless owner.
- Bridges domain modules with index schemas and runtime extensions.

## Domain Collaborations

- Registers selected platform domain modules into the registry. Social Graph is gated by `mod-social_graph` (required by Profiles); Flex by `mod-flex` (required by Docs); Forum selects Media without forcing Page Builder. The native Forum Taxonomy adapter selects publication tag names from the shared Tag vocabulary projection on the supplied connection and refuses unrelated language fallbacks. The selected Category copy uses the same strict Taxonomy owner materializer, validating complete requested IDs before omitting unavailable localized copy.
- Bridges product indices when `mod-product` feature is enabled.
- Retains explicitly registered Product Taxonomy factories; the serving host materializes the default selected Product Taxonomy binding after Category lifecycle cleanup is composed. Declaration-only distribution does not publish a cleanup-less native factory.
- Bridges inventory stock index when `mod-inventory` feature is enabled.
- Bridges AI translation factories when `ai-translation` feature is enabled.

## Minimum Contract Set

### Input DTOs/Commands

- `build_registry`: Assembles and returns configured `ModuleRegistry`.
- `build_runtime_extensions`: Seeds and materializes runtime extensions from active module registry.
- `composition_identity`: Calculates deterministic sha256 fingerprint from registered module metadata.
- `generate_static_distribution`: Takes validated `ModuleStaticDistributionWorkItem` and generates distribution artifacts.

### Domain Invariants

- Composition identity hash is deterministic, 64-character lowercase hex string, and uniquely identifies active module set.
- All registered modules maintain proper dependency order and invariant initialization.
- Dynamic extension collisions are rejected at registration time.
- All public models and errors implement `Debug`, `Clone`, and `PartialEq`.

### Events / Outbox Side Effects

- Assembles event consumers and schema providers into shared runtime context.
- Read and composition operations are side-effect free.

### Errors / Failure Codes

- `StaticDistributionGenerationError::InvalidWorkItem`: Work item payload or build configuration is invalid.
- `StaticDistributionGenerationError::Serialization`: JSON serialization error during artifact generation.
- `rustok_core::Error::Validation`: Registration collision when identical port factory is already registered.

## Inventory stock Index bridge

`mod-inventory` selects an Inventory-owned nonlocalized stock schema and a native-reader source
only when `InventoryModule` actually contributed its runtime selection. The existing schema,
source-factory and mutation-event catalogs remain canonical; no second Index registry is added.
The source factory also contributes the real sealed event listener through the Index module's
listener lifecycle after shared source materialization. Executable hosts do not read Inventory
tables or own Inventory conversion rules.

The bridge requires Auth's current worker service context for the exact source consumer. It
uses the original owner record/change IDs, minimum committed versions, retained tombstones,
generic Index persistence and an original-identity durable replay enqueue on activation.
Absent credentials/capabilities or failed persistence never acknowledge as successful no-ops.
Product and other source factories retain their existing selection and remote consumers.
Source presence does not establish authorization, tenant schema readiness, worker operation,
Index freshness, client recovery or authoritative cutover.

The concrete bounded bridge is documented in [inventory-index.md](docs/inventory-index.md).
It is authored, not compiled or deployed evidence. Canonical Index materialization registers the
selected-only generic worker using its single shared runtime; job/checkpoint result verification
is not a second ACK ledger. Failed-job retry/operator recovery, credentials/deployment, backend
and full operator-client parity remain pending. No extra stock transport/UI is exposed.

## Optional AI Order reader

`build_runtime_extensions` rejects duplicate `SharedAiOrderStatusReaderFactory`
values. Both features and both registry entries are necessary. Missing policy
or settings ports yield no reader. A previous pair entry or unresolved tenant
row blocks enrichment until a reviewed transition. No pair feature, module,
worker or independent settings writer is registered.

## Staged Category Media retention adapter

With `mod-taxonomy` and `mod-media`, `TaxonomyCategoryMediaRetentionAdapter::new`
accepts one selected `MediaAssetPorts` pair and implements Taxonomy's confirmed
retain contract. It checks exact tenant/asset/assignment/owner identity on the
retain response and a fresh lookup. It is not registered automatically; the host
must prove paired public-delivery and retention authority and owner namespace
admission before activation. No release or presentation mutation is implemented.

`TaxonomyCategoryMediaRuntime` is an explicit trusted deployment binding of public image delivery and paired asset ports. The server publishes the retention port only if the selected public/read/write instances match the binding. Deployment selection must attest that all three belong to one Media owner. No automatic seed or fallback.

The staged binding now supplies a named `taxonomy_category_media_release`
EventHandler from the exact selected Media pair. It accepts only the validated
sealed committed-detachment fact; calls Media release for the exact tenant,
Taxonomy namespace, assignment and asset; then confirms absence by exact lookup.
Failures return a handler error and do not acknowledge delivery. The same
assignment/asset uses the same release key on replay. Registration into the
boot-owned dispatcher and the authorized Media service identity remain pending;
no publisher or subscriber is active. Regression definitions are unrun.

The explicit deployment binding is now admitted in the common host extension
composition and captured by the Taxonomy module listener registry. Request and
dispatcher snapshots share the same selected public/read/write instances.
Absent bindings register no listener; inconsistent or duplicate selection fails
closed. A running dispatcher cannot switch its binding, and the worker profile
requires the existing durable transactional Events writer. The owner commands
still do not publish detachment events or populate assignment IDs. Remote Media
namespace authorization, digest admission and coordinated cutover remain pending.
The registration regression is authored, not compiled or executed.

The staged bridge supplies distinct namespace grants for retain/lookup and
service release/lookup. Media owner ports and authenticated gRPC dispatch
enforce them before receipt replay; the standalone bearer needs explicit
authorization. Existing deployment-wide bearer trust is unchanged. No writer,
protected assignment, digest admission or production activation is implied.
Regression definitions are unrun.

Staged Category Media reconciliation is read-only and walks independent
Category and Media-hold pages (maximum 50 rows each; up to 100 exact hold
identities per Category page). The selected Media pair supplies exact lookup
and namespace-scoped list. Audit reports legacy slots, missing/mismatched
holds, duplicate assignment observations, invalid local slots and orphan
candidates. It rejects out-of-scope, duplicate or non-progressing Media
responses, and bounds reverse lookup results. An orphan observation is not
positive committed-detachment evidence: in-flight retain, partial backfill
and ambiguous commits remain possible. Neither scan is a distributed
snapshot; run both under quiescence for cutover evidence. No repair, release,
durable pending-attempt recovery or runtime operator endpoint is enabled.
Index/plan verification and owner-real integration remain pending. Source
regression definitions are unrun.

Staged command composition now includes an explicit retained Global Category
service command and an opt-in in-process Product Taxonomy adapter constructor.
Both require durable Events before retaining; Product checks the request's
public provider identity against the selected retention runtime, preserves
its membership recheck and presentation CAS, and constructs clear context
without public Media access. The default Product factory and existing
transport routes are unchanged; no deployment automatically selects the
retained constructor. These are source entry points, not activation or a
cutover admission token. The SQL fence, proposed ADR, missing durable
pending-attempt recovery, all-writer/tenant cascade coverage, digest
regeneration and owner-real verification still block production cutover.
Source regression definitions are unrun.


### Static installation settings authority

`compiled_module_settings_schemas()` resolves the owner settings declared in
package manifests embedded alongside the compiled modules. Scaffold registers
each module and its package bytes in the same registry entry. Installer schema
reads and composition digests use that entry.
`registered_module_settings_schema(registry, slug)` uses the same parser for a
single module in the serving registry. The server calls it for settings edits,
activation and compensation that re-enables a module. A known empty schema is
valid. A promoted module without an embedded package contract remains
unavailable to this resolver. The composition hash uses snapshot version 2
and binds the canonical schema digests alongside module identity. Both server
and CLI must be built from matching package contracts. Review and re-sign
a previous v1 signed composition before using it with snapshot version 2.
