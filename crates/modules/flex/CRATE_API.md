# flex / CRATE_API

## Public surface

### Primary Public Types and Signatures

- `pub struct FlexModule`: Native RusToK module engine implementing `RusToKModule` and `MigrationSource`.
- `pub mod attached`: Attached-mode field definitions, policies, entity references, and value payload resolution.
- `pub mod attached_definitions`: Definitions for attached custom fields bound to core entities.
- `pub mod attached_field_policy`: Policy enforcement for attached field values and validation rules.
- [`flex-ports`](ports/Cargo.toml): the portable operational interfaces are
  `FlexAttachedSchemaReadPort`, `FlexVersionedAttachedSchemaReadPort`,
  `FlexAttachedFieldPolicyReadPort`, `FlexAttachedValuesReadPort<C>` and
  `FlexAttachedValuesTransactionPort<T>`. The latter two expose scoped exact-locale
  and bounded batch proofs for explicitly declared owner-value storage. The
  generic Flex-owned and schema-only storage profiles use the same opaque
  FlexDonorId and selected FlexDonorRegistry.
- `in_process_attached_values_read_port` and
  `in_process_attached_values_transaction_port`: native owner factories for the
  above storage contracts; take the selected FlexDonorRegistry at composition.
- FlexVersionedSchemaTables and FlexVersionedSchemaReadService: an explicit
  entity-specific dedicated projection, not a built-in consumer table.
- FlexDonorDescriptor: owner-provided entity key, storage profile, optional
  additional authorization and optional versioned projection. The library
  never creates registrations for named consumers.

- `pub mod standalone`: Standalone flex schemas, entries, and schema-driven entity instances.
- `pub mod standalone_field_policy`: Standalone field policy resolution, validation, and storage.
- `pub mod standalone_translation`: Localized field translation port, snapshot, and progress contracts.
- `pub mod standalone_translation_changes`: Translation journal change tracking and resource state.
- `pub mod events`: Domain events for schema and entry lifecycle transitions.
- `pub mod graphql`: Root schema queries and mutations for Flex capability.

## Platform Capability Bindings

- **RusToKModule Implementation**: `FlexModule` in `src/module.rs`
- **Module Slug**: `flex`
- **Module Name**: `Flex`
- **Permissions**: `FLEX_SCHEMAS_CREATE`, `FLEX_SCHEMAS_READ`, `FLEX_SCHEMAS_UPDATE`, `FLEX_SCHEMAS_DELETE`, `FLEX_SCHEMAS_LIST`, `FLEX_SCHEMAS_MANAGE`, `FLEX_ENTRIES_CREATE`, `FLEX_ENTRIES_READ`, `FLEX_ENTRIES_UPDATE`, `FLEX_ENTRIES_DELETE`, `FLEX_ENTRIES_LIST`, `FLEX_ENTRIES_MANAGE`
- **MigrationSource**: Delegates migrations, explicit `MigrationDependencyDescriptor`
  and `MigrationSafetyMetadata` to its internal migration source. The public
  `flex::cache_generation` helpers are the single DDL implementation used by
  Flex and historical donor migrations.

## Domain Collaborations

- **`rustok-core`**: Module lifecycle, migration safety metadata, and runtime extension contracts.
- **`rustok-events`**: Transactional domain events for flex schema and entry mutations.
- **`rustok-translation-targets`**: Standalone and attached translation target provider integration.
- **Consumers**: selected owners provide their own declarations, storage and business authorization; Flex imports no consumer runtime.

## Minimum Contract Set

### Input DTOs/Commands

- `CreateFlexSchemaCommand`: Target schema slug, name, field descriptors, and tenant context.
- `UpdateFlexSchemaCommand`: Schema updates, field additions, or deprecations.
- `CreateFlexEntryCommand`: Schema identifier, dynamic field values map, and tenant context.
- `UpdateFlexEntryCommand`: Target entry ID, field value modifications, and expected revision.
- `AttachedPayloadResolutionInput`: Raw payload input for resolving and validating attached field values.

### Domain Invariants

- **Strict Tenant Isolation**: All schema definitions, entries, and values are strictly partitioned by tenant ID without cross-tenant bleed.
- **Attached administrative admission**: GraphQL definition, policy and attached-value operations require Flex RBAC, an authenticated matching tenant, effective enablement of both Flex and the explicitly mapped donor owner in one policy snapshot, and a registered adapter. Standalone operations do not require a donor; REST and GraphQL use the same host-composed uncached effective-policy reader and deny unavailable authority. Serving standalone schema/entry CRUD writes additionally hold the Modules composition and lifecycle cursor locks on the owner transaction before Flex row writes. Serving attached definition create/update/deactivate/reorder use the same owner transaction admission with both Flex and donor enabled; historical definition count admission takes the stronger tenant lock before composition/cursor. Serving native attached-value commands for User, Order, Topic, Category and Accounting also recheck effective owner admission within their host transaction; Product dispatches through its selected owner ports. Policy writes, Translation commands, remote FBA and full credential revocation require separate evidence; ordinary donor operations and owner cleanup remain separate. See [cross-owner inventory](docs/implementation-plan.md#cross-owner-flex-inventory--2026-12-24-codegraph-investigation) for remaining native authority and lifecycle gaps.
- **Field Type Invariants**: Values must conform to the defined field type (text, number, boolean, json, date, relation) before persistence.
- **Migration Safety Classes**: All migrations declare explicit safety constraints (`ExpandContract`, `PreActivation`).
- **Translation Clock Isolation**: Localized fields maintain exact change journal clocks decoupled from host persistence timestamps.

### Events / Outbox Side Effects

Field definitions and values are validated in the owner transaction. Events notify downstream projections and caches after commit.

- Schema creation, update, and deletion publish typed events through the selected Events writer (`flex_schema_created_event`, `flex_schema_updated_event`, `flex_schema_deleted_event`).
- Entry mutations publish typed events through the selected Events writer (`flex_entry_created_event`, `flex_entry_updated_event`, `flex_entry_deleted_event`).

### Errors / Failure Codes

- `FlexError::NotFound`: Requested schema, entry, or field does not exist.
- `FlexError::Validation`: Input payload failed schema type validation or constraint.
- `FlexError::Conflict`: Duplicate slug or concurrent revision conflict.
- `FlexStandaloneFieldPolicyError`: Failure resolving or applying field policy constraints.
