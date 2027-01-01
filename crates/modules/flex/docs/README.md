# Flex — Custom Fields System

Flex is one capability owner. Its numbered migrations live in `src/migrations`
and the shared generation DDL in `src/cache_generation.rs`, compiled as part of
`flex`. The global migrator uses `FlexModule`; donor migration identities,
ordering, safety metadata and shared generation-table prerequisites remain intact.

> **Attached mode status:** Flex is the single capability owner, with six explicit donors and published FBA schema/policy/native value contracts. Selected donor integrations and uniform lifecycle evidence remain in progress; see the [conformity queue](./implementation-plan.md#uniform-donor-conformity-queue).
> **Standalone mode status:** Phase 5 — in active implementation (transport-agnostic contracts, persistence/service layer, GraphQL and REST surfaces already live; rollout/governance contract already fixed, full integration verification remains as separate verification debt).
> **Module-system wiring status:** Phase 4.6 is now live: `flex` is registered in `modules.toml` as a `capability_only` ghost module with `rustok-module.toml` and runtime `FlexModule`; GraphQL roots/runtime/DTO and REST contract DTO belong to `crates/modules/flex`, while `apps/server` remains the HTTP/persistence/composition adapter.
> Not implemented → [`implementation-plan.md`](./implementation-plan.md)

> `FieldDefinition.is_localized` determines where a value is stored. Standalone schema copy uses `flex_schema_translations`. Standalone entries keep shared values in `flex_entries.data` and locale values in `flex_entry_localized_values`. Attached fields follow the donor's storage contract. Donors on shared attached storage use `flex_attached_localized_values`; Accounting stores document annotations in its own document fields table.

> Cleanup/backfill of residual inline locale-aware payloads must be done via migrations; the runtime path must not read donor/base-row inline localized JSON as a canonical fallback.
> Authoring accepts only a valid normalized locale and reads only that exact row. Presentation fallback belongs exclusively to read resolution and must never seed a locale or become input to a write.

On PostgreSQL, the schema-copy, standalone-entry and attached-value journals
publish final cursor positions in commit order under a shared tenant fence.
Existing positions remain unchanged; consumers whose state was already stale
must reconcile their copy from the owner. Journal writers need `UPDATE` in
addition to `INSERT`; the migrations do not add ChangeCursor support on SQLite.

---

## Purpose

Serving administrative attached-value writes for User, Order, Forum, Category and Accounting evaluate Flex and the explicit donor's current static module policy in the actual mutation transaction. User follows tenant parent → Auth user → Modules composition/lifecycle; Order and Forum follow tenant parent → Modules policy → donor owner row, loading definitions from the same transaction. Category retains its existing schema-generation/owner revision lock order. Accounting loads the schema under the schema generation lock before updating its annotation row. Order and Forum expose only explicit embedded attached-value commands, not private persistence helpers. Detached fixture adapters, ordinary donor commands and owner hard-delete cleanup retain their contracts. Product owner and Translation command admission remain open.

`flex` owns custom-field schemas, policies and standalone entries. Attached mode extends donors through their owner contracts. Standalone schema/entry behavior is separate from process placement. The [FBA target](../../../../docs/backend/module-backend-architecture.md#storage-and-transactions) keeps donor values with their aggregate owners.

### Accounting document annotations

The attached donor `accounting.document` uses the journal transaction UUID
as its entity ID, regardless of the ledger document type. Flex owns the
per-tenant definitions and validates edits. Accounting owns the values and
the transaction that commits them. Annotation edits retain writer
attribution and preserve posted financial records.

Use the existing attached field-definition and value GraphQL operations.
Access requires both modules enabled and the matching Flex and Accounting
grants. [Accounting API examples](../../rustok-accounting/CRATE_API.md#document-custom-fields)

## Scope

- transport-agnostic field definition contracts, owner-owned row-to-core/view-source/command conversion mapping, persisted JSON shape helpers, lifecycle guardrails/events, cache invalidation event taxonomy and registry/orchestration helpers;
- owner-owned attached field-definition and standalone GraphQL query/mutation roots, runtime handle and input/output DTO without server dependencies;
- owner-owned standalone REST request/response DTO, request-to-command mapping and view mapping in `flex::rest`; server controller remains only an Axum adapter;
- owner-owned standalone fields_config parsing/schema building/serialization, localized field-key derivation, row-to-view mapping, entry normalize/defaults/strip/validate helper, shared/localized split, read resolution and PATCH merge helpers; server persistence adapter only exposes source traits, delegates Flex contract helpers and performs storage operations;
- multilingual storage/runtime contract for attached and standalone Flex payload;
- capability-only module metadata for `modules.toml` / `rustok-module.toml` / `ModuleRegistry`;
- rules by which donor persistence ownership stays with consumer modules.

## Integration

- `rustok-core::field_schema` supplies base types, validation rules and migration helpers;
- `crates/modules/flex` holds shared attached/standalone contracts and runtime metadata via `FlexModule`;
- `apps/server` remains the adapter/composition layer for SeaORM, REST handler and bootstrap; attached field-definition row-to-core/view/command mapping, create guardrails, persisted JSON shape helpers, persisted type-name normalization, lifecycle event construction and cache invalidation event taxonomy live in `flex::registry`, attached field-definition and standalone GraphQL roots/runtime/DTO/RBAC/error/event mapping live in `flex::graphql`, REST request/response DTO, request-to-command mapping and view mapping live in `flex::rest`, roots are connected via `[provides.graphql]`, and the host passes concrete standalone service, registry/cache and DB handle through `FlexGraphqlRuntime`;
- donor write/read paths are live for `user`, `product`, `order`, `topic`, `taxonomy.category`, and `accounting.document`.

## Verification

- `cargo xtask validate-manifest`
- `cargo xtask module validate flex`
- `node scripts/verify/verify-flex-multilingual-contract.mjs`

## Related documents

- [`implementation-plan.md`](./implementation-plan.md)
- [`../README.md`](../README.md)
- [`../../../docs/modules/manifest.md`](../../../../docs/modules/manifest.md)
- [`../../../docs/architecture/database.md`](../../../../docs/architecture/database.md)

---

## 0. Current Architecture Boundary

Canonical Flex module documentation lives in this file.

The current architecture is divided into three layers:

- `rustok-core::field_schema` stores base types, validators and migration helpers for attached mode;
- `crates/modules/flex` stores transport-agnostic orchestration, registry, field-definition row-to-core/view-source/command conversion mapping, persisted JSON shape helpers, attached field-definition lifecycle guardrails/events/cache invalidation taxonomy, standalone contracts, standalone fields_config/schema/key-derivation/row-view/entry validation/split/merge helpers, attached/standalone GraphQL roots/runtime/DTO and REST contract DTO/command mapping;
- `apps/server` holds the adapter/wiring layer: SeaORM, REST handler, cache/bootstrap and schema runtime registration. Owner roots come in via manifest codegen; concrete `FlexStandaloneSeaOrmService`, `FieldDefRegistry`, DB handle and cache adapter are created/passed only in the composition root through `FlexGraphqlRuntime`.

Under the [Channel language ADR](../../../../DECISIONS/2027-01-01-channel-owned-language-policy.md), Flex authoring consumes the exact selected operation locale rather than Tenant language authority. Mounted attached authoring now follows that decision; standalone operations still require cutover.

Standalone schema and entry list/find/create/update receive a canonical
`RuntimeLocale` from the operation. REST accepts the optional `locale` query
parameter; GraphQL accepts an optional `locale` argument on each of these
eight operations. Explicit locale selects exact authoring, independent of
Tenant or Channel publication policy. Omission uses the admitted host
presentation preference or the neutral seed; invalid explicit language
fails before owner work. Read fallback is separate from exact localized
patches. Serving writes still hold the original physical namespace and
Modules fences, and detached writes hold the active physical namespace.
All-locales deletion remains language-independent. See the
[independent standalone locale checkpoint](implementation-plan.md#independent-standalone-operation-locale-2027-01-01).

Attached mode is considered a working production contract. Standalone mode already has live GraphQL and REST API surfaces in `apps/server`; rollout/governance policy for this surface is now also fixed, and only the full integration verification remains open.

`flex` is not considered a regular bounded-context module. In the module system it lives as a capability-only ghost module: registry/RBAC/runtime metadata are formalized by the manifest layer, but donor persistence ownership stays with consumer modules.

---

### Opt-in registered native donor scaffolding

Use the following for a real, tenant-wide headless donor:

~~~bash
cargo xtask scaffold <module> --with-db --entity <name> --local-records --with-flex <Resource>
~~~

The renderer generates the owner transactional operations and tests, not
another Flex engine. A namespaced donor is declared by the selected module
hook, and the host binds the registered definition service and selected
value/admission ports. The admission obtains the Tenant parent and Modules
policy fence before Flex schema and owner row locks; exact canonical runtime
locale is validated without a Tenant language lookup. No switch means no Flex
dependency or registration. Mounted attached updates for User, Order, Topic,
Category, Accounting and embedded Product validate the explicit independent
authoring locale without requiring a publication grant. The same transaction
retains donor/owner authorization, scope, schema and lifecycle fences, and
all-locales cleanup remains language-independent. Channel activation governs
publication, not owner-local translation inventory. Ordinary donor-specific
authoring, standalone operations and remote-provider acceptance remain open.


**Known limitations / pending implementation:** generic values GraphQL,
Translation target/progress and mounted FFA or separately deployed owner
profiles are not generated by this initial native profile. UI and separate
deployment are optional future profiles, not prerequisites for Flex integration. Historical donors
retain their compatibility bindings; the all-owner mandatory second pass
remains open. Generated fixture admission is independent of the mounted
host and does not certify the latter. See the
[conformity queue](./implementation-plan.md#uniform-donor-conformity-queue).

## 1. What is Flex

Flex is the opt-in platform capability for runtime-defined custom fields. It reuses the pure types and validators in `rustok-core` while owning extension schema and policy semantics.

Flex exists **alongside** standard modules, not **instead of** them. It is an "emergency exit" for edge-cases:
- Standard domain modules (content, commerce, blog) are insufficient
- Creating a separate domain module is not practical
- Business wants custom fields without programming

### What Flex is for

✅ Custom fields for existing entities (attached mode)
✅ Runtime-defined data schemas
✅ Storing additional data in JSONB
✅ Marketing landing pages, forms, directories (standalone mode, Phase 5)

### What Flex is NOT for

❌ Replacement for standard modules (content, commerce, blog)
❌ Storing critical data (orders, payments, inventory)
❌ Creating complex relational links
❌ Alternative to normalized tables

---

## 2. Architecture Laws (HARD LAWS)

The [Taxonomy/Flex ownership ADR](../../../../DECISIONS/2026-08-22-taxonomy-category-flex-ownership.md)
and [FBA owner ports ADR](../../../../DECISIONS/2026-11-11-canonical-fba-owner-ports.md)
govern this contract.

| Rule | Required behavior |
|---|---|
| One capability owner | Flex owns definition, validation, localization, policy, and reusable attached-value semantics. Donors do not implement a second custom-field engine. |
| Backend FBA | Consume the portable selected `flex-ports` contracts; no donor runtime dependency on Flex's implementation, direct foreign storage, or backend GraphQL. Only a composition root selects native implementations. Approved historical DDL imports are not runtime dependencies. |
| Opt-in | No implicit registration for a JSON/metadata column; no automatic Flex requirement for every module. A missing required selected provider fails closed, not by switching to a local implementation. |
| Domain ownership | The donor owns aggregate identity, tenant/actor admission, invariants, values and lifecycle. Flex supplies shared semantics/storage participants, never a replacement for normalized critical data. |
| Atomicity | Native donor updates and dependent Flex values and required effects commit or roll back together; a remote port never claims to share a local transaction. |
| Schema-first | Validate against exact active definitions; malformed active persisted schemas fail closed. Missing locale values are not write-time fallback. |
| Tenant isolation | Validate tenant, entity type, entity ID and locale at both admission and selected-provider proof. |

### Uniform attached donor standard

Use this checklist for every existing and new attached integration. The
standard is the behavior and public interface, not identical physical tables.
Order/Topic's native localized storage proof is a useful implemented reference;
generic Category definitions and Product/Accounting owner-local values are
different storage profiles, not separate custom-field engines.

| Area | Canonical requirement |
|---|---|
| Registration | An explicit stable entity identity with a canonical owner and module lifecycle mapping; new donors use namespaced identities. Register only real consumers, through the selected native host or explicitly selected remote profile. The reusable extension point must carry the owner identity rather than require a new handwritten branch in shared code for each donor. Existing historical aliases remain until a separately admitted migration. |
| Module files | In a new native donor put the binding in `src/integrations/flex.rs` (if needed), register in `src/module.rs`, and keep owner use cases in `src/services/`. Dependency is `flex-ports` and existing core utilities, not `flex` serving runtime. |
| Definition control plane | Reuse Flex's generic definition storage and common create/update/deactivate/reorder commands, field limit, scope, stable position/key ordering, bounded active reads and cache generation; historical User/Product/Order/Topic tables use one compatibility adapter. Never create a new per-donor definitions table/CRUD stack simply to onboard an entity. |
| Schema and policy | Consume selected, scoped schema and policy providers; verify tenant, donor and definition bounds. Active schema reads query at most the limit plus one overflow row; overflow fails closed rather than returning a truncated schema. The schema generation fence precedes definition row locks, and counts are checked under the fence for both create and inactive-to-active update. Never interpret a generation as an aggregate revision. |
| Read | Use owner-authorized entity IDs and a coherent snapshot. Read exact locale for editing; presentation may use only the explicitly admitted preferred locale and fallback, never an arbitrary stored locale or language parent. Explicit Flex reads return active custom fields only, not reserved owner metadata or historical values. Bound and deduplicate batch queries and verify response identity/scope. |
| Write | Lock/admit the aggregate using its documented owner ordering; use common pure validation/default/split/merge helpers, preserve unrelated reserved metadata, and replace exact localized fields through selected native participant or owner-local adapter. Verify replacement content by exact readback and complete cleanup by absence of remaining values before commit. Required provider absent/invalid is a typed error, never silent success. |
| Lifecycle | Donor hard deletion, required value cleanup, translation tombstone and dependent outbox effects must be atomic where co-located. Soft-delete/restore retained values follow donor policy. Disabled Flex is not permission to bypass required cleanup. |
| Transport | Backend uses typed FBA ports; GraphQL/REST/native SSR are adapters of admitted owner operations, not alternate business logic or backend transports. Remote service boundaries require deadline, verified response, revision and replay evidence, not implicit second transactions. |
| Verification | Prove tenant/donor/locale isolation, mandatory-provider absence, malformed or foreign proof rejection, exact-locale vs fallback, bounded list, create/update rollback, definition race, field capacity, lifecycle cleanup, and selected native/remote profile as applicable. Include both owner and Flex checks. |

The shared native schema serialization protocol lives in
`rustok-core::field_schema::generation`, beside the shared validation primitives.
Flex's definition mutations acquire its exclusive generation fence. Historical
Product, Order and Topic owners take an optimistic generation observation before
reading definitions and confirm it under a shared transaction lock immediately
before commit, after lifecycle, policy, aggregate and outbox work. A changed
generation rejects the whole command and requires a retry; the
shared lock allows unrelated value writes to confirm concurrently and prevents
a definition mutation from crossing the final commit window. SQLite uses the
existing transaction-local no-op update serialization point. The singleton is
a mandatory native migration prerequisite even for an empty active schema,
not a per-resource revision. Product's standalone profile instead confirms the
exact revision of its local versioned schema projection; this does not claim
an atomic fence against changes in a remote Flex database. Forum Fork and Split
use the same preparation and selected native localized participant for the new
topic's defaults; source custom fields are not implicitly inherited. Missing
create metadata is an empty object, not an explicitly supplied null value.
Generic native
participants retain their existing exclusive schema-then-owner lock protocol.

This is the accepted target, not a certificate that every existing donor is
already compliant. The [migration and conformity matrix](./implementation-plan.md#uniform-donor-conformity-queue)
tracks each distinct gap. The [native scaffolding guide](../../../../docs/backend/module-backend-implementation.md#connecting-platform-capabilities)
points generated owners to this checklist; a generator may enable Flex only
when it emits real selected bindings and executable integration evidence.

---

## 3. Two Modes

### Attached mode (implemented, Phases 0–4)

Custom fields are attached to existing entities via donor payload and, for `is_localized=true`,
via parallel localized records:

```
"Give me custom fields for users"
  → user_field_definitions (definitions table)
  + users.metadata (shared / non-localized data)
  + flex_attached_localized_values (locale-aware attached values)
```

### Standalone mode (Phase 5, live GraphQL surface + incomplete rollout)

Arbitrary schemas and entries without binding to existing entities:

```
"Give me an arbitrary entity 'landing-page'"
  → flex_schemas (schema definition)
  + flex_entries (shared/non-localized record)
  + flex_entry_localized_values (locale-aware payload per entry)
```

Both modes use the same type library from `rustok-core::field_schema`.

---

## 4. Core types (`rustok-core/src/field_schema.rs`)

### 4.1 FieldType — 14 Field Types

```rust
pub enum FieldType {
    Text,        // Single-line text
    Textarea,    // Multi-line text
    Integer,     // i64
    Decimal,     // f64
    Boolean,     // true/false
    Date,        // ISO 8601 date (YYYY-MM-DD)
    DateTime,    // ISO 8601 date-time
    Url,         // URL with format validation
    Email,       // Email with format validation
    Phone,       // Phone (with optional regex)
    Select,      // Single option from a list
    MultiSelect, // Multiple options (array)
    Color,       // Hex color (#RRGGBB)
    Json,        // Arbitrary JSON (with depth guardrail)
}
```

### 4.2 Validation Rules by Type

| FieldType   | JSON type        | min/max              | pattern | options |
|-------------|------------------|----------------------|---------|---------|
| Text        | String           | string length        | ✅      | —       |
| Textarea    | String           | string length        | ✅      | —       |
| Integer     | Number (i64)     | numeric value        | —       | —       |
| Decimal     | Number (f64)     | numeric value        | —       | —       |
| Boolean     | Boolean          | —                    | —       | —       |
| Date        | String (ISO)     | —                    | —       | —       |
| DateTime    | String (ISO)     | —                    | —       | —       |
| Url         | String           | string length        | —       | —       |
| Email       | String           | string length        | —       | —       |
| Phone       | String           | string length        | ✅      | —       |
| Select      | String           | —                    | —       | ✅      |
| MultiSelect | Array\<String\>  | element count        | —       | ✅      |
| Color       | String (#RRGGBB) | —                    | —       | —       |
| Json        | Any              | — (see depth)        | —       | —       |

### 4.3 ValidationRule and SelectOption

```rust
pub struct ValidationRule {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub pattern: Option<String>,
    pub options: Option<Vec<SelectOption>>,
    pub error_message: Option<HashMap<String, String>>, // localized messages
}

pub struct SelectOption {
    pub value: String,
    pub label: HashMap<String, String>, // {"en": "Active", "ru": "Active_RU"}
}
```

### 4.4 FieldDefinition — Portable DTO

```rust
pub struct FieldDefinition {
    pub field_key: String,                              // snake_case, unique per tenant+entity scope
    pub field_type: FieldType,
    pub label: HashMap<String, String>,                 // {"en": "Phone", "ru": "Phone_RU"}
    pub description: Option<HashMap<String, String>>,
    pub is_localized: bool,
    pub is_required: bool,
    pub default_value: Option<serde_json::Value>,
    pub validation: Option<ValidationRule>,
    pub position: i32,
    pub is_active: bool,
}
```

### 4.5 CustomFieldsSchema — Validator

```rust
impl CustomFieldsSchema {
    /// Build a schema from a list of definitions (from DB, config, JSONB)
    pub fn new(definitions: Vec<FieldDefinition>) -> Self;

    /// Validate metadata. Empty list = valid.
    pub fn validate(&self, metadata: &serde_json::Value) -> Vec<FieldValidationError>;

    /// Fill default_value for missing fields
    pub fn apply_defaults(&self, metadata: &mut serde_json::Value);

    /// Remove fields not in the schema
    pub fn strip_unknown(&self, metadata: &mut serde_json::Value);

    /// Only active definitions in position order
    pub fn active_definitions(&self) -> Vec<&FieldDefinition>;
}
```

### 4.6 HasCustomFields trait

```rust
pub trait HasCustomFields {
    fn entity_type() -> &'static str;          // "user", "product", "topic"
    fn metadata(&self) -> &serde_json::Value;
    fn set_metadata(&mut self, value: serde_json::Value);
}
```

### 4.7 Migration helper

```rust
    /// Create a `{prefix}_field_definitions` table in any module's migration.
    /// One line of code — and the module gets a full custom fields table.
pub async fn create_field_definitions_table(
    manager: &SchemaManager<'_>,
    prefix: &str,       // "user" → creates "user_field_definitions"
    _parent_table: &str,
) -> Result<(), DbErr>;

pub async fn drop_field_definitions_table(
    manager: &SchemaManager<'_>,
    prefix: &str,
) -> Result<(), DbErr>;
```

Creates a table with columns: `id`, `tenant_id`, `field_key`, `field_type`, `label`,
`description`, `is_required`, `default_value`, `validation`, `position`, `is_active`,
`created_at`, `updated_at`.
Indexes: `UNIQUE(tenant_id, field_key)`, `idx_{prefix}_fd_tenant_active`.

### 4.8 SeaORM entity macro

```rust
/// Generates a SeaORM entity for the field_definitions table in one line.
rustok_core::define_field_definitions_entity!("user_field_definitions");
// Generates: Entity, Model, ActiveModel, Column, Relation, PrimaryKey
```

### 4.9 JSONB query helpers

```rust
/// metadata->>'key' = 'value'
pub fn json_field_eq(column, key: &str, value: &str) -> Condition;

/// metadata ? 'key'  (key exists)
pub fn json_field_exists(column, key: &str) -> Condition;

/// metadata->>'key'  (for ORDER BY)
pub fn json_field_extract(column, key: &str) -> SimpleExpr;

/// metadata @> '{"key": value}'  (contains)
pub fn json_field_contains(column, key: &str, value: serde_json::Value) -> Condition;
```

---

## 5. Guardrails

| Guardrail | Value | Status | Where checked |
|-----------|-------|--------|---------------|
| Max active attached fields / total definitions (including archived) | **50 / 500** per tenant and donor | ✅ implemented | same generation-fenced admission for generic and historical definitions; bounded list/reorder, overflow is an error |
| Max standalone fields per schema | **50** | ✅ implemented for standalone | `validate_create_schema_command()` / `validate_update_schema_command()` before adapter/service layer |
| Standalone schema slug length | **64** chars | ✅ implemented for standalone | `validate_create_schema_command()` before writing to `flex_schemas.slug VARCHAR(64)` |
| Standalone schema name length | **255** chars | ✅ implemented for standalone | create/update validators before writing to `flex_schema_translations.name VARCHAR(255)` |
| Standalone entry relation type length | **64** chars | ✅ implemented for standalone | `validate_create_entry_command()` before writing to `flex_entries.entity_type VARCHAR(64)` |
| Standalone entry status format and length | `^[a-z][a-z0-9_]*$`, **32** chars | ✅ implemented for standalone | create/update entry validators before writing to `flex_entries.status VARCHAR(32)` |
| Max nesting depth (`FieldType::Json`) | **2 object levels** | ✅ implemented | `validate_field_value()` |
| Decoded Flex data budget | **1 MiB per payload, 256 KiB per field, 4,096 JSON nodes, depth 16** | ✅ implemented | shared `validate_value_payload()` / field budget, before merge and after defaults |
| Definition budgets | **1,024 bytes regex, 256 KiB regex compiled/DFA budget; 256 select options; 128 locales/map, 4 KiB/string, 256 KiB localized definition text** | ✅ implemented | shared `validate_definition_shape()` |
| Validation on write | **Strict** | ✅ implemented | `CustomFieldsSchema::validate()` |
| `field_key` format | `^[a-z][a-z0-9_]{0,127}$` | ✅ implemented | `is_valid_field_key()` |
| Locale key format | BCP 47 short | ✅ implemented | `is_valid_locale_key()` |
| Mandatory pagination | Yes | ✅ implemented | `fieldDefinitions` GraphQL query |
| Timeout for JSONB operations | 5s | ⬜ TODO | DB query timeout |

### 5.1 JSON Depth Counting Method — Variant A (arrays are transparent)

For `FieldType::Json`, only JSON object levels `{…}` are counted. Arrays `[…]` do not create a level.

| Value | Object-depth | Allowed? |
|----------|-------------|-----------|
| `42` / `"hello"` / `true` / `null` | 0 | ✅ |
| `[1, 2, 3]` | 0 | ✅ |
| `{"key": "value"}` | 1 | ✅ |
| `{"items": [1, 2, 3]}` | 1 | ✅ |
| `{"address": {"city": "NY"}}` | 2 | ✅ (boundary) |
| `{"items": [{"id": 1, "name": "x"}]}` | 2 | ✅ (array is transparent) |
| `{"a": {"b": {"c": 1}}}` | 3 | ❌ `NestingTooDeep` |

**Why Variant A:** the pattern `{"items": [{"id":1}]}` appears constantly in any CMS. When counting arrays it would give depth=3 and be blocked without benefit. Variant A with limit 2 specifically prohibits triple object nesting.

**Implementation:** `json_object_depth()` + `MAX_JSON_NESTING_DEPTH = 2` in `rustok-core/src/field_schema.rs`.
The independent resource budget counts **both arrays and objects** for total depth
(and all keys/values for size/node limits); transparent arrays cannot circumvent it.
Budget bytes are decoded UTF-8 key/string lengths plus a fixed 16-byte charge per
JSON value, not the wire body length. Transport/body limits remain separate.
Mixed donor metadata is split before Flex validation; unrelated owner metadata is
still governed by its owner.
**Error:** `FieldErrorCode::NestingTooDeep` with current depth and limit in message.

### 5.2 Common definition and value admission

All create/update paths (generic attached, historical attached and standalone)
use the same pure `rustok-core::field_schema::validate_definition_shape`.
Validation includes normalized localized labels/descriptions/error messages,
finite ordered and type-compatible constraints, bounded valid regex, unique
machine-readable select option values, nonnegative position, and a valid default
even on an archived definition. The merged candidate is checked under the schema
generation/row lock, before persistence or event emission. Active definitions from
storage/selected providers undergo the same semantic validation; malformed legacy
rows fail closed rather than silently losing constraints. Historical definitions can
be deactivated or repaired under the normal mutation guard; migration is required
for changes that reinterpret persisted values.

Value payloads are objects, including when no Flex fields are active. Explicit
scalar/array/null payloads fail; absence of a patch remains distinct from null.
Non-null fields must match their declared type. Multi-select is a set; duplicate
values cannot satisfy a minimum count. URLs are absolute HTTP(S) links with a host
and no embedded credentials (not permission to fetch arbitrary URLs). Dates use
canonical YYYY-MM-DD. DateTime retains both documented local naive ISO datetime
and offset-bearing RFC 3339 forms; callers requiring an instant must use the
offset-bearing form. Integer JSON tokens support i64; floating tokens must be
integral and within the exact interoperable integer range ±(2^53−1). Decimal
remains f64 for general numeric extension data, not an exact monetary amount.

### 5.3 Non-destructive schema evolution

The normal attached edit path cannot change field key, type or localized/shared
storage identity, remove/rename select values, add/change a regex, or narrow an
existing min/max constraint without explicit owner migration proof. Labels,
descriptions, position, widening/removal of restrictions and new select options
remain editable. Making an existing field required (or reactivating a required
field) needs a valid non-null default; it is applied on subsequent exact-locale
writes, never copied from a different locale. A newly defined attached required
field deliberately requires a value on subsequent writes; introduce it as optional
first if existing donors have not been prepared. A standalone schema can be
redesigned freely while it is proven empty under its schema lock; once entries
exist, retain definitions, deactivate instead of removing them, and add required
fields only with a valid default. Inactive standalone schemas reject entry writes.

Ordinary attached and standalone patches use the same bounded exact-locale
merge and preserve archived shared and localized values in their original
storage scope, including while all definitions are temporarily inactive. An
explicit Flex patch cannot write an unknown or inactive field on any registered
owner's Flex update path. Historical mixed metadata preserves unrelated owner content and
continues to use its existing owner admission law. Deactivation is not deletion;
hard-deletion and explicit cleanup remain separate authorized lifecycle operations.
The compatibility adapter can still read/migrate previously stored legacy inline
localized values; normal definition edits no longer trigger an implicit scope move.
No automatic cross-owner data rewrite is attempted. A controlled migration/backfill
contract for deliberately incompatible evolution is a follow-up, not an implicit
relaxation of the validation policy.

#### Explicit checked evolution

A caller may send `verifyExistingValues: true` in the existing GraphQL
`updateFieldDefinition` or `updateFlexSchema` input (standalone REST:
`verify_existing_values`). It requests a bounded, complete verification before
narrowing min/max, changing a regex or removing select options. The default
remains the non-destructive edit policy above.

- Native attached donors with a selected `FlexValues` declaration and standalone
  Flex schemas can prove their complete exact storage. Historical owner values
  and owner annotations are **not** covered by the generic definition store:
  an explicit verification request is rejected until their owner supplies
  equivalent evidence.
- Under the same mutation fence, verify every scoped shared row and every exact
  retained locale (including disabled locales and archived field values).
  Reject malformed rows, values outside the candidate constraints, or a value
  in the wrong storage scope. No fallback, default seeding or value conversion
  is used for the proof. A valid proof allows the schema update and its existing
  generation/revision/outbox transaction; failure leaves everything unchanged.
- The online scan has a budget of 2,048 stored rows, 32 MiB encoded data and
  32 rows per page; exceeding it is a refusal, not a partial approval. Larger
  datasets need an owner-controlled maintenance migration with an equivalent
  complete proof and exclusive admission.
- To rename a select option without losing data, first add the new option,
  replace values through the existing owner write path in every exact locale,
  then remove the old option with verification enabled. For a narrower text
  rule, repair the offending values through normal writes first. Type, key,
  localization scope and required-field guarantees cannot be bypassed by
  this option; those changes still require deliberate migrations.

Raw field-definition, validation-rule and select-option JSON rejects unknown
members instead of silently dropping misspelled constraints. Malformed legacy definitions must
be deactivated or repaired under an explicit owner migration, not interpreted
as a weaker schema.

#### Recheck invariants for data preservation

- A required field's existing non-null default cannot be removed while it stays
  required, even in checked mode: a scan of stored rows does not prove absence
  of missing values across the entire donor population.
- Attached verification scans by stable row-ID keysets, not offsets. Hard donor
  deletion can remove rows without taking the schema fence (to avoid reversing
  owner locks); this must never skip a surviving invalid row in the next page.
- A legacy same-key value in both shared and localized storage can be normalized
  only if both copies agree, or if exactly one exists. Conflicting copies cause
  a typed refusal before storage changes; resolve the conflict via deliberate
  owner repair. Once a localized legacy copy is safely moved into shared storage
  its exact old row is removed, avoiding a stale conflict on the next edit.
- Multi-step native Flex storage mutations require a caller-owned transaction.
  Shared/localized replacements and prepared envelopes reject non-object values
  before any delete or update. An explicit empty object is a clear; malformed
  JSON is not. Donor/tenant identities must be valid.
- Standalone live entry views project only active definitions from their
  canonical storage scopes; unknown/archived values remain stored but never
  shadow current values or appear in normal entry responses. A locale with
  only archived fields does not suppress a legitimate presentation fallback.
  Mutating adapters build the fallible response before commit.

---

## 6. How to Connect Flex to a Module (5 Steps)

Each module = ~50 lines of new code. Everything else is in core.

### Step 1: Migration

```rust
// crates/utils/rustok-migrations/src/m20260315_000001_create_user_field_definitions.rs
use rustok_core::field_schema::create_field_definitions_table;

async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    create_field_definitions_table(manager, "user", "users").await
}
async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    drop_field_definitions_table(manager, "user").await
}
```

### Step 2: SeaORM Entity

```rust
rustok_core::define_field_definitions_entity!("user_field_definitions");
```

### Step 3: HasCustomFields for the Entity

```rust
impl HasCustomFields for user::Model {
    fn entity_type() -> &'static str { "user" }
    fn metadata(&self) -> &serde_json::Value { &self.metadata }
    fn set_metadata(&mut self, value: serde_json::Value) { self.metadata = value.into(); }
}
```

### Step 4: Service

```rust
pub async fn get_schema(db: &DatabaseConnection, tenant_id: Uuid) -> Result<CustomFieldsSchema> {
    let rows = user_field_definitions::Entity::find()
        .filter(Column::TenantId.eq(tenant_id))
        .filter(Column::IsActive.eq(true))
        .order_by_asc(Column::Position)
        .all(db).await?;

    Ok(CustomFieldsSchema::new(rows.into_iter().map(|r| r.into_field_definition()).collect()))
}
```

### Step 5: Validation in Mutations

```rust
let schema = UserFieldService::get_schema(db, tenant_id).await?;
let mut metadata = input.custom_fields.unwrap_or(json!({}));
schema.apply_defaults(&mut metadata);
let errors = schema.validate(&metadata);
if !errors.is_empty() {
    return Err(custom_field_validation_error(errors));
}
```

---

## 7. Current Consumers (attached mode)

| Module | Table | entity_type | donor payload |
|--------|---------|-------------|---------------|
| Auth (host adapter) | `user_field_definitions` | `"user"` | `users.metadata` + `flex_attached_localized_values` |
| Product | `product_field_definitions` / versioned schema projection | `"product"` | `products.metadata` + Product-owned `product_attached_localized_values` |
| Order | `order_field_definitions` | `"order"` | `orders.metadata` + `flex_attached_localized_values`, selected native storage port |
| Forum | `topic_field_definitions` | `"topic"` | `forum_topics.metadata` + `flex_attached_localized_values`, selected native storage port for administration and ordinary CRUD |
| Taxonomy | `flex_attached_field_definitions` | `"taxonomy.category"` | `flex_attached_values` + `flex_attached_localized_values`, with Taxonomy identity/revision |
| Accounting | `flex_attached_field_definitions` | `"accounting.document"` | Accounting-owned `accounting_document_fields`, not shared Flex value storage |

Historical definition tables use identical shapes and are adapted by the host
registry; generic donors share the Flex definitions table. Product's localized
data was moved to its owner table by its historical migration, and Accounting's
document annotations are owner-local. Order now selects Flex's transaction
storage port; Forum also selects it for ordinary operations. Other donor/host
boundaries remain under review. See the [Flex cross-owner inventory](implementation-plan.md#cross-owner-flex-inventory--2026-12-24-codegraph-investigation).

---

## 8. Admin API (GraphQL)

### Queries

```graphql
fieldDefinitions(entityType: String, pagination: PaginationInput!): [FieldDefinition!]!
fieldDefinition(entityType: String, id: UUID!): FieldDefinition
```

### Mutations

```graphql
createFieldDefinition(input: CreateFieldDefinitionInput!): FieldDefinition!
updateFieldDefinition(id: UUID!, input: UpdateFieldDefinitionInput!): FieldDefinition!
deleteFieldDefinition(entityType: String, id: UUID!, idempotencyKey: String!, expectedRevision: String!): DeleteFieldDefinitionPayload!
reorderFieldDefinitions(entityType: String, items: [FlexDefinitionOrderInput!]!, idempotencyKey: String!): [FieldDefinition!]!
```

Create requires `input.idempotencyKey` (a stable caller-owned key). An exact retry
returns the historical creation receipt; reuse with a different definition or
actor conflicts. The original definition and its Outbox event commit together
with the receipt. Update/reactivation uses the same receipt authority and
requires `input.idempotencyKey` plus `input.expectedRevision`. Obtain that
opaque revision from `fieldDefinition` or `fieldDefinitions` by selecting
`revision` together with the definition. An exact replay returns the stored
historical result even after another edit; a new operation with a stale
revision conflicts before effects. Definition timestamps advance monotonically
at persisted microsecond resolution, so restoring old content does not revive
an old revision. Soft deactivation requires the stable key and the definition
revision too. Reorder supplies the **entire** ordered list of
`{ definitionId, expectedRevision }` items, including retained inactive
definitions. A missing, duplicate, added or changed member rejects the
entire operation. Each reordered row advances its revision and publishes
the existing scoped `FieldDefinitionUpdated` event; all events, rows and
one immutable reorder receipt commit together. A retry must use the same
key and exact original order/observations. Empty reorder is valid only
for an empty directory.

### Routing by entityType

Requests are routed through `FieldDefRegistry`. Host composition selects
owner adapters at startup; malformed donor identifiers and duplicate
registrations are rejected rather than replacing the existing service.
In serving composition only selected owners are registered. A missing
composition authority grants no donor; detached fixtures remain explicit.
This does not itself implement portable third-party attached-value commands.

```rust
let mut registry = FieldDefRegistry::new();
registry.register(Arc::new(UserFieldRepo))?;
registry.register(Arc::new(ProductFieldRepo))?;
// ...

// In resolver:
let repo = registry.get(entity_type)?; // → FlexError::UnknownEntityType if not found
```

### RBAC

| Surface | Typed permissions |
|---------|-------------------|
| Attached field definitions query roots | `flex_schemas:list`, `flex_schemas:read` |
| Attached field definitions mutations | `flex_schemas:create`, `flex_schemas:update`, `flex_schemas:delete` |
| Standalone schema queries/mutations | `flex_schemas:*` |
| Standalone entry queries/mutations | `flex_entries:*` |

Typed permission checks go through `require_permission(...)` in GraphQL and `RequireFlex*` extractors in the REST adapter layer.
Attached custom field filling remains tied to the donor write-path and its own entity permissions.

---

## 9. Events

### Emitted Events

```rust
DomainEvent::FieldDefinitionCreated { tenant_id, entity_type, field_key, field_type }
DomainEvent::FieldDefinitionUpdated { tenant_id, entity_type, field_key }
DomainEvent::FieldDefinitionDeleted { tenant_id, entity_type, field_key }
```

### Consumers

```rust
// Schema cache invalidation
FieldDefinitionCreated | FieldDefinitionUpdated | FieldDefinitionDeleted => {
    schema_cache.invalidate(tenant_id, entity_type);
}

// Audit
FieldDefinition* => {
    audit_logger.log(AuditEventType::ConfigurationChange, ...);
}
```

### Cascade policy

- Entity deletion (user, product) → metadata is deleted together (CASCADE at row level)
- Soft delete field definition (`is_active=false`) → data in metadata is not touched
- Hard delete field definition → `strip_unknown()` on next write

---

## 10. Schema Caching

```rust
const SCHEMA_CACHE_TTL: Duration = Duration::from_secs(300); // safety net

/// Per (tenant_id, entity_type) cache.
/// Primary invalidation: via FieldDefinition* events.
/// Secondary: TTL as safety net.
pub struct SchemaCache {
    inner: DashMap<(Uuid, String), (Instant, CustomFieldsSchema)>,
}
```

Implementation: Moka cache + event-driven invalidation on mutations + listener on `FieldDefinition*` EventBus events. In the agnostic layer, helpers `list_field_definitions_with_cache()` and `invalidate_field_definition_cache()` + port `FieldDefinitionCachePort` are available.

---

## 11. Error Handling

```rust
pub enum FlexError {
    UnknownEntityType(String),                        // → "UNKNOWN_ENTITY_TYPE"
    TooManyFields { entity_type: String, max: usize },// → "TOO_MANY_FIELDS"
    InvalidFieldKey(String),                          // → "BAD_USER_INPUT"
    DuplicateFieldKey(String),                        // → "BAD_USER_INPUT"
    NotFound(Uuid),                                   // → "NOT_FOUND"
    ValidationFailed(Vec<FieldValidationError>),       // → "VALIDATION_FAILED" + fields
    Database(String),                                 // → "INTERNAL_ERROR"
}
```

All errors are mapped through transport-agnostic `flex::map_flex_error()`; in GraphQL only adaptation to `FieldError` with corresponding codes in error extensions is performed.

---

## 12. Standalone mode (Phase 5 — GraphQL + REST live, rollout/governance contract fixed)

At the current stage, for standalone mode already live:

- `FlexSchemaView`, `FlexEntryView`
- `CreateFlexSchemaCommand`, `UpdateFlexSchemaCommand`
- `CreateFlexEntryCommand`, `UpdateFlexEntryCommand`
- `FieldDefinitionViewSource` + `FieldDefinitionView::from_source()` for owner-owned mapping from persisted field-definition rows to Flex view
- `FieldDefinitionSource` + `field_definition_from_source()` + `impl_field_definition_source!` for owner-owned mapping from persisted field-definition rows to core `FieldDefinition`
- Canonical `CreateFieldDefinitionCommand` and `UpdateFieldDefinitionCommand`; historical adapter input names are aliases, not duplicate DTOs.
- `field_definition_label_json()`, `field_definition_description_json()` and `field_definition_validation_json()` for owner-owned persisted JSON shape label/description/validation
- `field_definition_cache_invalidation_target()` for owner-owned selection of events that invalidate attached field-definition cache
- `validate_field_definition_create()`, `field_definition_position_or_next()`, `field_definition_type_name()` and `field_definition_*_event()` for owner-owned lifecycle policy attached field definitions; server persistence adapters only perform SeaORM lookup/count/write and call these helpers
- `FlexStandaloneService`
- `normalize_and_validate_standalone_entry`
- `parse_standalone_fields_config`, `build_standalone_custom_fields_schema`, `serialize_standalone_fields_config` and `standalone_localized_field_keys`
- `StandaloneSchemaViewSource`, `StandaloneSchemaTranslationSource`, `StandaloneEntryViewSource`, `standalone_schema_view_from_source` and `standalone_entry_view_from_source`
- Guardrail validators: `validate_create_schema_command`, `validate_update_schema_command`, `validate_create_entry_command`, `validate_update_entry_command` now check JSON-object form for payload, normalized identifiers/statuses/schema names, limit of 50 fields per schema and DB-column length caps for schema slugs/names, as well as entry `entity_type`/`status`.
- Orchestration helpers: `list/find/create/update/delete` for schemas and entries
- GraphQL queries/mutations in `crates/modules/flex/src/graphql` for schemas and entries with shared `AuthContext` / `TenantContext` and separate `flex_schemas:*` / `flex_entries:*` permission gates
- REST endpoints in `apps/server`: `/api/v1/flex/schemas*` and `/api/v1/flex/schemas/{schema_id}/entries*` with the same tenant-scoped RBAC gates; request/response DTO, command mapping and view mapping come from `flex::rest`

A live rollout/governance contract already applies for the standalone surface:

- attached field-definition and standalone GraphQL transport belong to `crates/modules/flex`, roots are connected via manifest codegen, REST contract DTO belong to `flex::rest`, and the server only registers runtime, concrete persistence/registry/cache adapters and Axum REST handler;
- `flex` is registered in `modules.toml` as a `capability_only` ghost module with `rustok-module.toml` and runtime `FlexModule`;
- capability wiring is verified via `cargo xtask validate-manifest` and `cargo xtask module validate flex`;
- multilingual DB/runtime drift is verified via `node scripts/verify/verify-flex-multilingual-contract.mjs`;
- access to schemas/entries goes only through tenant-scoped `flex_schemas:*` and `flex_entries:*` permission gates;
- the server remains the canonical validator of lifecycle and transport policy; thin clients do not introduce their own rollout/governance contract locally.

Full integration verification remains open; the follow-up backlog no longer includes `indexer/cascade-delete`, but still includes expanding test coverage and further evolution of the standalone surface.

### Data model

```sql
-- Arbitrary schema definitions
CREATE TABLE flex_schemas (
    id          UUID PRIMARY KEY,
    tenant_id   UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    slug        VARCHAR(64) NOT NULL,       -- 'landing-page', 'feedback-form'
    fields_config JSONB NOT NULL,
    is_active   BOOLEAN NOT NULL DEFAULT true,
    UNIQUE (tenant_id, slug)
);

CREATE TABLE flex_schema_translations (
    schema_id    UUID NOT NULL REFERENCES flex_schemas(id) ON DELETE CASCADE,
    locale       VARCHAR(32) NOT NULL,
    name         VARCHAR(255) NOT NULL,
    description  TEXT,
    PRIMARY KEY (schema_id, locale)
);

-- Data records
CREATE TABLE flex_entries (
    id          UUID PRIMARY KEY,
    tenant_id   UUID NOT NULL,
    schema_id   UUID NOT NULL REFERENCES flex_schemas(id) ON DELETE CASCADE,
    entity_type VARCHAR(64),               -- NULL = standalone
    entity_id   UUID,                      -- NULL = standalone
    data        JSONB NOT NULL,
    status      VARCHAR(32) NOT NULL DEFAULT 'draft'
);
CREATE INDEX idx_flex_entries_data   ON flex_entries USING GIN (data);
CREATE INDEX idx_flex_entries_entity ON flex_entries (entity_type, entity_id);

CREATE TABLE flex_entry_localized_values (
    entry_id     UUID NOT NULL REFERENCES flex_entries(id) ON DELETE CASCADE,
    locale       VARCHAR(32) NOT NULL,
    tenant_id    UUID NOT NULL,
    data         JSONB NOT NULL DEFAULT '{}',
    PRIMARY KEY (entry_id, locale)
);
CREATE INDEX idx_flex_entry_localized_values_owner
    ON flex_entry_localized_values (tenant_id, entry_id);
```

### Guardrails standalone mode

- Max relation depth = 1 (no recursive populate)
- Schema slugs fit in `VARCHAR(64)`, schema names — in `VARCHAR(255)`, entry relation types — in `VARCHAR(64)`, entry statuses — in `VARCHAR(32)`.
- Entry statuses must be pre-normalized machine identifiers (`^[a-z][a-z0-9_]*$`) without surrounding whitespace.
- FlexEntry A can reference User/Product ✅
- FlexEntry A → FlexEntry B → FlexEntry C ❌

Implementation details — in [`implementation-plan.md`](./implementation-plan.md).

---

## See Also

- [`implementation-plan.md`](./implementation-plan.md) — not yet implemented (Phase 4 debts, Phase 4.5, 5, 6)
- [`rustok-core/src/field_schema.rs`](../../../libs/rustok-core/src/field_schema.rs) — source code of core types
- [`_index.md`](../../../../docs/modules/_index.md) — central module documentation index
