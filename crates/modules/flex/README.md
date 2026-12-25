# flex

`flex` contains the complete Flex module for attached and standalone modes,
including its nine historical numbered migrations, their ordering and safety
declarations, and the shared field-definition cache-generation DDL. Consumers
use this module or its existing public ports; migrations are not a separate
Cargo package or installable module.

## Purpose

- Provide transport-agnostic registry contracts for Flex field definitions.
- Let any domain module opt in to runtime-defined custom fields with a minimal adapter instead of rebuilding definitions, validation, localization and transport.
- Keep module-to-module dependencies clean while host adapters supply persistence and runtime wiring.

Flex is the single runtime custom-fields module for all domains. Flex is explicit product opt-in.
A domain entity does not become a Flex donor merely because it has a `metadata`/JSON column.
Donor-specific values and business invariants remain with their aggregate owners under the canonical
FBA owner-ports decision. Reusing the Flex package, its schema history or its public ports is not by
itself a requirement to activate Flex administration for a tenant. Do not create additional selectable
custom-field modules per donor.

Attached read resolution projects only currently active localized definitions from localized rows.
Retired rows cannot override shared donor metadata or suppress locale fallback. Shared-only reads do
not query the localized-value table; this is not permission to drop historical schema or data.

## Responsibilities

- `FieldDefinitionService` trait.
- `FieldDefRegistry` runtime registry.
- Command/view DTOs plus owner-owned row-to-core, view-source, command-to-adapter-input mapping, persisted JSON shape, lifecycle guardrail, type-name, event helpers, and cache invalidation event taxonomy for field-definition CRUD orchestration.
- Owner-owned attached field-definition, attached field-policy, and standalone GraphQL query/mutation roots, runtime handle, permission checks, and input/output DTOs under `flex::graphql`.
- Owner-owned standalone REST request/response DTOs, request-to-command mappings, and view-to-response mappings under `flex::rest`; the server controller remains only the Axum adapter.
- Owner-owned standalone fields_config parsing/schema building/serialization, localized field-key derivation, row-to-view mapping, entry normalization/schema validation, shared/localized split, read resolution, and PATCH merge helpers; server persistence adapters only expose source traits and adapt SeaORM rows into storage calls.
- Flex-owned attached-field governance policy keyed by tenant + donor entity type + field key, with typed data classification, explicit AI-export admission, fail-closed resolution, and owner-visible explicit/default provenance.
- `FlexModule` capability-only runtime metadata for the manifest-driven module registry.

## FBA ownership target

Flex is a capability owner. It owns field schemas, policies and standalone entries.
Donor owners retain attached values and atomic updates with their aggregates.
Flex GraphQL delegates Product attached values to Product's selected ports.
The read port supports [embedded and gRPC deployment](../rustok-product/ports/README.md#deployment-configuration).
Update and delete go through the selected Product command port. Remote Product
mutations require the GraphQL `idempotencyKey` argument. Product persists the
result atomically with the donor values, revision and event.
Product persists its localized values in `product_attached_localized_values`.
The [canonical FBA layout](../../../docs/backend/module-backend-implementation.md#remote-fba-module-layout)
uses donor ports for value operations and Flex ports for schema and policy access.
[`flex-ports`](ports/README.md) publishes attached schema and policy reads without
storage or a Flex runtime dependency. The host registers an embedded Flex provider
for the catalog's Product and variant projections. It reads active Product definitions
through the existing registry. Flex GraphQL resolves explicit and default governance
policies through the policy port.
Donor owners can decode definitions and validate and localize their own values
using `rustok-core::field_schema` with a schema supplied by the Flex port. Flex uses
the same routines for its attached storage path.

For the legacy `product` definition store, a migration installs a per-tenant
revision that advances in the transaction editing `product_field_definitions`,
including reorder and deactivation. The embedded versioned read port returns a
full snapshot with the revision and definitions read in the same transaction.
The initial revision is zero, including for tenants with existing definitions.
The standalone Flex service exposes this read over gRPC. Product can refresh
its own database over that port. Remote policy access remains pending.
For standalone mutations and attached definitions, the embedded host supplies a
`TransactionalEventWriter` from the selected Events runtime. The change and its
event commit in the same transaction. Standalone schema mutations use the
published envelope ID for the corresponding Translation change entry.
Other donors continue to use shared attached storage and host
wiring pending migration that preserves Translation and change history. The
`capability_only` classification is current module metadata.

### Configured versioned schema service

Run the Flex service with its service feature. The deployment must explicitly
supply the PostgreSQL database and versioned definition projection; the
capability does not select any particular owner.

- RUSTOK_FLEX_DATABASE_URL: migrated PostgreSQL database.
- RUSTOK_FLEX_SCHEMA_ENTITY_TYPE: the exact declared entity key.
- RUSTOK_FLEX_SCHEMA_DEFINITIONS_TABLE and RUSTOK_FLEX_SCHEMA_REVISIONS_TABLE:
  validated, deployment-selected dedicated table identifiers for the single declared entity. Tables with a shared entity discriminator are refused.
- RUSTOK_FLEX_SCHEMA_GRPC_BEARER_TOKEN and RUSTOK_FLEX_SCHEMA_TENANTS (one to 128
  distinct comma-separated UUIDs): credential restricted to the selected entity and tenants.
- RUSTOK_FLEX_SERVICE_BIND (defaults to 127.0.0.1:7444),
  RUSTOK_FLEX_SERVICE_TLS_CERT_PATH and RUSTOK_FLEX_SERVICE_TLS_KEY_PATH, or
  explicitly enabled RUSTOK_FLEX_SERVICE_ALLOW_INSECURE_LOOPBACK=true on loopback.

The older owner-specific server settings must be replaced by these explicit
bindings; consumer credentials may retain consumer-local names. No central
Flex administration UI is required for any native integration.

## Donor policy

The runtime donor registry is assembled exclusively from selected owner declarations, not from a built-in list, JSON columns or existing database rows.

- `user` is the required Auth donor. `product`, `order`, `topic`, and `taxonomy.category` are historical persisted identities declared by their respective selected native owner hooks. Retained schema tables or cached definitions cannot register an absent owner. Embedded schema reads (including the versioned Product port) and policy reads use the same donor admission. The standalone versioned provider uses explicitly configured entity and table identities. Deployment membership does not establish tenant activation or donor mutation authorization. All attached administrative GraphQL operations require both Flex and the explicitly mapped donor owner to be enabled in the same effective tenant-policy snapshot, as well as a registered adapter and existing Flex RBAC. Standalone administration requires Flex alone, with REST and GraphQL using the same uncached, host-composed effective-policy reader rather than reading explicit tenant override rows. An unavailable reader fails closed. Ordinary donor business paths and cleanup do not inherit this admin gate. Request admission is supplemented for the six serving standalone schema/entry CRUD mutations by the existing Modules composition and tenant lifecycle cursor locks in the actual persistence transaction (tenant parent first, then composition/cursor, then Flex rows). The owner uses PostgreSQL READ COMMITTED or SQLite writer admission; missing or denied write authority rolls back before domain effects. The detached adapter remains explicitly outside serving composition. Serving attached definition create/update/deactivate/reorder also open the owner transaction through that shared host admission, requiring Flex and the explicit donor owner. The stronger tenant-parent lock is taken before Modules locks because historical create paths require it for count admission. Detached registries are explicit; ordinary donor business writes are unchanged. Serving attached User, Order, Forum and Category update/delete use transaction-bound Flex and explicit donor admission. User takes its Auth identity lock before Modules policy, while Order/Forum use their existing owner row fences and transaction-local definitions after policy. Category retains its schema-generation/owner revision ordering. Ordinary donor writes and owner deletion cleanup are unaffected. Product owner admission (embedded and remote), both field-policy stores, Translation owner writes, post-commit readback, complete credential/permission revocation fences and PostgreSQL contention verification remain open.
- `forum.topic` is intentionally extensible through Flex. Optional tenant-defined fields may augment a topic, while status/lifecycle, category binding, content, routes, moderation, counters, accepted-solution semantics and access policy remain normalized Forum-owned state.
- `taxonomy.category` is an active generic attached donor. Taxonomy owns built-in category identity/hierarchy/localized copy/presentation and aggregate lifecycle; Flex owns only administrator-defined extension fields and their attached Translation projection.
- `accounting.document` is registered with the embedded Accounting module. Flex owns definitions and validation. Accounting owns the shared and exact-locale annotations on each journal transaction.
- Future donors such as groups/profiles must opt in only with a demonstrated product surface and must reuse Flex rather than introduce a module-local custom-fields engine.

Critical normalized business invariants remain in their owner modules even for Flex-enabled entities.

## Multilingual status

The current Flex multilingual contract is already partially live and must be treated as canonical by contributors and agents:

- `FieldDefinition` carries explicit `is_localized` semantics in `rustok-core`, registry DTOs, GraphQL inputs, and attached-mode persistence.
- Attached-mode registered consumers include `user`, `product`, `order`, `topic`, `taxonomy.category`, and `accounting.document`.
- Standalone schema UI copy (`name`, `description`) no longer belongs in `flex_schemas`; it is stored in `flex_schema_translations`.
- Standalone entry payloads no longer treat inline locale-aware JSON as the canonical path: shared values stay in `flex_entries.data`, while locale-aware values live in `flex_entry_localized_values`.
- Donors still on the shared storage use `flex_attached_localized_values`. Topic uses `forum_topics.metadata` for shared donor payload plus the same parallel localized-value contract. The Product migration leaves these donors and the Taxonomy Translation journal in place.
- Cleanup migrations remove residual inline locale-aware Flex payloads from donor metadata and standalone entry base rows; runtime resolves only shared payload plus parallel localized records.
- Authoring accepts only a valid normalized locale and prepares locale-aware updates from that exact row. When a definition changes storage scope, the write can carry forward the previous value while preserving any value already authored in the target scope. Read-time fallback remains a presentation concern.
- Attached field-definition, attached field-policy, and standalone schemas/entries GraphQL surfaces are live through manifest-driven host composition. Policy queries expose effective classification/export admission plus whether the value is explicit; policy set/reset mutations require `flex_schemas:update`, validate the donor/field through the existing registry, and persist only through the Flex-owned policy API. GraphQL roots, runtime handle, permission checks, error mapping, event publication where applicable, and DTOs are owner-owned in `flex::graphql`. Standalone REST contract DTOs and view mappings are owner-owned in `flex::rest`, while server only supplies the Axum handler adapter, concrete standalone persistence adapter, and attached registry/cache/DB wiring through `FlexGraphqlRuntime`. Rollout/governance is enforced through the `capability_only` ghost-module manifest, `mod-flex` host wiring, explicit `flex_schemas:*` / `flex_entries:*` RBAC, and repo-side validation (`cargo xtask validate-manifest`, `cargo xtask module validate flex`, `node scripts/verify/verify-flex-multilingual-contract.mjs`, `node scripts/verify/verify-flex-standalone-contract.mjs`).
- The neutral `flex/attached_localized_value` Translation provider is registered for the `taxonomy.category` donor when `mod-flex + mod-taxonomy` are composed. It exposes exact list/read, validate/apply, aggregate progress, and the Flex-owned bounded ChangeCursor over the same durable owner state.
- Attached dynamic fields use the Flex-owned `flex_attached_field_policies` plane rather than extending every donor definition table. `FlexDataClassification` is typed, missing policy resolves to `tenant_private` with `ai_export_allowed=false`, and secret/immutable-transaction policy can never enable AI export. The registered Category provider is decorated with this live policy while content revisions and ChangeCursor remain owner-content evidence.
- Full end-to-end integration coverage remains an explicit verification debt; do not treat it as a contract gap or as permission to reintroduce inline localized storage.

Do not implement new Flex multilingual behavior from older plans that assume inline localized copy in base rows or treat JSON blobs as the canonical multilingual storage path.

## Attached Translation change evidence

Flex owns mutation tracking and revision semantics for Translation resources projected from generic
attached custom fields. Host wiring may register or expose the capability, but must not rebuild these
semantics in the application layer.

- PostgreSQL stores durable per-resource state plus an ordered attached Translation change journal.
- Exact localized-value mutations and translation-relevant field-definition mutations feed the same resource evidence.
- A resource revision is a stable event-time token `attached:N`, scoped to that resource rather than to an unrelated donor/global revision.
- Multiple affected rows, trigger paths, or OLD/NEW schema fan-out within one database transaction collapse to one external revision per resource.
- Field-definition UPDATE/DELETE captures affected OLD resource ids before FK cascades and NEW resource ids after cascades.
- Owner hard delete records the final `deleted` tombstone in the same transaction as donor cleanup/deletion.
- The Flex-owned ChangeCursor reader captures a high-water mark and returns only journal rows bounded by that mark, so a page cannot drift as concurrent writes arrive.
- State backfill establishes revision `1` for pre-existing attached Translation resources without fabricating historical journal events.
- Attached Translation snapshots use the same durable `attached:N` state for `resource_revision`; the previous Taxonomy-owner/schema hash is no longer a revision source.
- Snapshot list/read composition uses one PostgreSQL repeatable-read snapshot for donor existence, Flex schema, exact localized values and durable resource revision. Apply rereads the durable revision after mutation inside the same serialized write transaction.
- Aggregate progress reads the same durable per-resource revisions in one PostgreSQL repeatable-read snapshot; non-PostgreSQL progress fails closed instead of synthesizing another revision source.

Classification/export policy is deliberately orthogonal to this content revision stream. It is resolved
live when field snapshots are exposed and must be reread by an export path; changing policy does not
manufacture an attached content revision or ChangeCursor row.

The journal/state migration is the ExpandContract / PreActivation foundation, snapshot revision cutover
is complete, and the `taxonomy.category` provider is now host-registered. Pilot/production promotion
remains blocked until retained PostgreSQL migration, concurrent CAS/idempotent replay, aggregate-progress,
schema fan-out, hard-delete tombstone, change-cursor recovery, and attached-field policy evidence is
collected. Do not add polling reconstruction, a compatibility revision branch, a second provider, or a
permissive AI-export fallback while that evidence gate is open.

## Interactions

- Depends on `rustok-core` (`FlexError`, `FieldType`, `ValidationRule`).
- Depends on `rustok-events` (`EventEnvelope`).
- Registered in `modules.toml` as a capability-only ghost module with `flex_schemas:*` and `flex_entries:*` permissions.
- Consumed by manifest-driven host schema composition, REST, bootstrap wiring and the neutral Translation target registry; GraphQL ownership, REST DTO/command-mapping ownership, field-definition row/view/command/persisted-JSON/lifecycle policy ownership, standalone fields_config/schema/key-derivation/row-view/entry validation/split/merge ownership, attached-field classification/export policy, and attached Translation revision/change ownership are in this crate, while the host supplies persistence/registry/cache and donor composition adapters.

## Entry points

- `flex::FlexModule`
- `flex::FieldDefRegistry` (fallible registration; one validated adapter per donor)
- `flex::FieldDefinitionService`
- `flex::{CreateFieldDefinitionCommand, UpdateFieldDefinitionCommand, FieldDefinitionView, FieldDefinitionViewSource}`
- Canonical Flex create/update definition command DTOs (historical adapters use aliases).
- `flex::graphql::{FlexQuery, FlexMutation, FlexGraphqlRuntime}`
- `flex::graphql::{FieldDefinitionObject, CreateFieldDefinitionInput, UpdateFieldDefinitionInput, DeleteFieldDefinitionPayload}`
- `flex::graphql::{AttachedFieldPolicyObject, AttachedFieldDataClassification, SetAttachedFieldPolicyInput, ResetAttachedFieldPolicyInput}`
- `flex::graphql::{FlexSchemaObject, FlexEntryObject, CreateFlexSchemaInput, UpdateFlexSchemaInput, CreateFlexEntryInput, UpdateFlexEntryInput, DeleteFlexPayload}`
- `flex::rest::{CreateFlexSchemaRequest, UpdateFlexSchemaRequest, CreateFlexEntryRequest, UpdateFlexEntryRequest, FlexSchemaResponse, DeleteFlexResponse}`
- `flex::{parse_standalone_fields_config, build_standalone_custom_fields_schema, serialize_standalone_fields_config, standalone_localized_field_keys}`
- `flex::{StandaloneSchemaViewSource, StandaloneSchemaTranslationSource, StandaloneEntryViewSource, standalone_schema_view_from_source, standalone_entry_view_from_source}`
- `flex::normalize_and_validate_standalone_entry`
- `flex::{FlexDataClassification, FlexAttachedFieldPolicy, FlexAttachedFieldPolicyResolution, FlexAttachedFieldPolicyStore, FlexAttachedFieldPolicyResolver}`
- `flex::{resolve_attached_field_policies, resolve_attached_field_policy_resolutions, upsert_attached_field_policy, delete_attached_field_policy}`
- `flex::FlexAttachedTranslationTargetProvider`
- `flex::FlexAttachedTranslationProgressTargetProvider`
- `flex::FlexAttachedTranslationPolicyTargetProvider`
- `flex::FlexAttachedTranslationChangeReader`
- `flex::load_attached_translation_resource_revisions`

## Docs

- Public API contract: [CRATE_API.md](./CRATE_API.md)
- Module documentation: [`docs/README.md`](./docs/README.md)
- Implementation plan: [`docs/implementation-plan.md`](./docs/implementation-plan.md)
- Platform Taxonomy/Flex Category plan: [`../../docs/architecture/taxonomy-flex-category-platform-plan.md`](../../../docs/architecture/taxonomy-flex-category-platform-plan.md)
- Platform docs index: [`../../docs/index.md`](../../../docs/index.md)
