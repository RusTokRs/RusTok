# Implementation plan for `flex`

## FBA target

Publish Flex schema and policy contracts in `flex-ports`. Bind donor values through
each donor's public ports. Preserve atomic donor writes, scoped policy admission,
Translation revisions and change delivery during the migration from shared attached
storage. Both embedded and remote provider profiles require operation evidence.
See the [owner ports ADR](../../../../DECISIONS/2026-11-11-canonical-fba-owner-ports.md).

## Current state

`flex` currently runs as an embedded custom-fields capability with `capability_only` metadata.
Attached mode extends explicit donor contracts. Standalone mode owns schemas and
entries. The six explicit attached donors are `user`, `product`, `order`,
`topic`, `taxonomy.category` and `accounting.document`, with registration
conditional on the selected owner. Taxonomy Category and Accounting document
reuse generic Flex definitions; the latter retains its own annotation storage.
The historical four tables now share one compatibility definition adapter.
The [live conformity queue](#uniform-donor-conformity-queue) tracks open
selected-provider, lifecycle and scaffolding gaps.

`forum.topic` remains an intentional attached donor. Optional tenant-defined fields may extend a
topic, but Forum-critical state such as lifecycle/status, category binding, content, route identity,
moderation, counters, accepted-solution semantics and access policy stays normalized and Forum-owned.

Taxonomy owns `taxonomy.category` identity, hierarchy, built-in localized presentation and aggregate
lifecycle. Flex owns only administrator-defined extension fields plus the Translation projection of
those extension fields. The attached Translation owner foundation provides exact source/target
snapshots, revision-safe/idempotent apply, aggregate progress, durable PostgreSQL per-resource state,
an ordered bounded ChangeCursor, schema-change fan-out and same-transaction hard-delete tombstones.
Snapshot `resource_revision` is the Flex-owned durable `attached:N` token. Taxonomy aggregate
revision remains a serialization/CAS mechanism for owner mutation; it is not a second Translation
resource revision.

`flex/schema_copy` is already a registered Translation target. The neutral
`flex/attached_localized_value` provider is now also registered for the `taxonomy.category` donor
when `mod-flex + mod-taxonomy` are composed. It exposes list/read/validate/apply, aggregate progress
and the bounded Flex ChangeCursor over the same owner contracts and durable `attached:N` revision.
Attached dynamic fields now have a separate Flex-owned classification / AI-export policy plane keyed
by `(tenant_id, entity_type, field_key)`. Translation enriches live field descriptors through that
policy without changing content revisions or ChangeCursor semantics. Missing policy remains
`tenant_private + ai_export_allowed=false`, and secret/immutable-transaction fields cannot be made
AI-exportable. The owner-owned GraphQL surface exposes effective policy plus explicit/default
provenance and RBAC-guarded set/reset mutations through the same Flex policy API. Production/pilot
promotion remains an evidence gate, not another provider or revision implementation step.

Portable backend contracts live in `flex-ports`; the Flex runtime owns the
definition registry, standalone operations and GraphQL/REST adapters. The server composes `FlexGraphqlRuntime`, SeaORM, registry/cache adapters and
Axum REST handlers only. Localized attached and standalone values use parallel storage; inline
localized JSON is not a canonical runtime fallback.

Localized authoring accepts only a valid normalized locale and starts from its exact row for both
attached and standalone updates. Presentation fallback is confined to explicit read resolution and
never becomes input to an authoring write.

## Cross-owner Flex inventory — 2026-12-24 CodeGraph investigation

Discovery baseline: local main `1921ce4f7e`. This is an owner-specific
investigation before the mandatory second round, not a certification of all
modules. Automation/Workflow are excluded. No production code, Cargo imports,
DDL, or deployment profiles changed in this investigation.

### Evidence and coverage

- CodeGraph's existing database contained 1,606 Flex nodes and 3,739 edges
  crossing the Flex directory in either direction (calls, imports, references,
  implements and instantiates). The inventory was obtained by joining both
  ends of every indexed edge to its source file; the directional edge TSV
  (`target/flex-codegraph-cross-owner-edges.tsv`) and CLI caller excerpts
  (`target/flex-codegraph-audit-callers.log`) are in the main target. Queries included
  `callers delete_generic_attached_values`, `prepare_attached_values_update`,
  `resolve_attached_payloads`, `FieldDefinitionService`, `FlexStandaloneService`,
  and `read_attached_schema`. Counts are **graph candidates, not FBA debts**:
  unqualified `as_str`, `db`, `new`, `clone` etc. produce name-resolution
  matches in unrelated modules (including Index, AI, Comments and UI crates).
- Graph index health: the initial index was stale and had 33,170 unresolved
  references from an interrupted sync. Bounded incremental attempts parsed the
  current files and partially resolved references; a retry hit CodeGraph's WAL
  valve because a reader pinned frames, and the final bounded resolution did not
  complete. Final `codegraph status --strict` says files are up to date but warns
  of 959,760 pending global references (5,649 pending in Flex files).
  The final partial graph has 1,667 Flex nodes and only 984 resolved external
  edges, exported in `target/flex-codegraph-cross-owner-edges-current-incomplete.tsv`.
  This reduction is an incomplete resolver, **not removal of architecture links**.
  Repair the graph/WAL and allow resolution to finish separately; do not raise
  memory/disk bounds blindly. **Do not mark the official second-round Flex
  review complete** until a successful sync and zero interrupted-run pending
  references are confirmed, irrespective of a green file-index status.
  The discovery results
  below were independently verified against the current source, all tracked
  Cargo manifests (normal/dev/build, feature flags), module manifests, host
  routes/registrations, storage tables, migrations, triggers, events and
  transaction paths; no conclusion depends solely on a stale graph edge.
- The portable package has five operational traits: schema read, versioned
  schema read, attached-field policy read, native scoped localized-value read
  and native transactional localized-value write. The latter two deliberately
  admit only `Order` and `Topic` through `FlexDonorId`. Pure value
  preparation/validation in Core and DTO mapping are not additional FBA
  operations. Do not force Product's or Accounting's owner-local storage into
  the historical shared-value table.
- There are six explicit attached donors, not just the two migrated ones:
  [entity_type.rs](../src/entity_type.rs) maps User→Auth, Product→Product,
  Order→Order, Topic→Forum, Category→Taxonomy and Document→Accounting.
  The registry registers all six only for their selected profiles. Root Flex
  itself imports shared API/Core/Events/Translation contracts, not another
  domain runtime. Most domain coupling occurs in host and Distribution
  adapters, so a passing Flex Cargo layout alone misses it.

### Operation-level inventory and migration queue

| Priority / boundary | Actual current path and authority | Classification / next action |
| --- | --- | --- |
| **P1 Forum → Flex (ordinary Topic, migrated after discovery)** | [topic.rs](../../rustok-forum/src/services/topic.rs): import preparation/persistence (33, 81, 166), batch list (1320), create/update preparation (1494, 1507), detail resolution (1561), create/update writes (2012, 2325). Three admitted admin operations already accept the native Flex transaction port (592–738); ordinary operations still invoke Flex runtime helpers. | **Open at discovery; migrated in `dc6e22f99a`.** Selected native participant for ordinary list/detail/create/update/import, with bounded batch chunks, exact locale, donor snapshot and same transaction. Keep soft-deleted Topic retention/reversal semantics; reject deleted-topic reads. Registry, REST, GraphQL, event/import callers must use the same binding. When only the Forum historical trigger remains, classify it under MP-05, not as runtime FBA debt. |
| **P1 Auth/User ↔ Flex (value cutover after discovery)** | [host attached adapter](../../../../apps/server/src/services/flex_attached_values.rs) reads/writes users.metadata and localized rows directly (177–277, 325–357, 449–477); [Auth administrator](../../../../apps/server/src/services/auth_admin_mutation_provider/user_admin.rs) calls Flex preparation/persistence in create (1480, 1524, 1627) and update (1841, 2110). [User GraphQL custom fields](../../../../apps/server/src/graphql/types.rs) resolves through the same raw helper (515). Auth's root [UserAdminMutationPort](../../rustok-auth/src/admin_mutations.rs) is not equivalent to a portable selected donor participant. | **Open at discovery; value cutover implemented.** The selected User native participant and Auth owner adapter now preserve scoped tenant/user/locale, reserved metadata, Auth/RBAC/Modules admission, rollback and consistent snapshot reads. Removed uncalled detached convenience wrappers. The historical schema-definition authority and Tenant locale review remain open. Auth still imports only the migration feature of the Flex root. |
| **P1 Taxonomy ↔ Flex (generic Category and deletion; cutover after discovery)** | [host adapter](../../../../apps/server/src/services/flex_attached_values.rs): native Category existence/revision calls, shared and localized generic values, schema barrier, update/delete (399–425, 540–634), cleanup (1471). [Distribution ProductCategoryFlexCleanup](../../rustok-distribution/src/product_taxonomy_port.rs) duplicates deletion/tombstone calls (563, 762–790). [Blog adapter](../../rustok-content-orchestration/src/blog_taxonomy.rs) passes the host cleanup through a selected Blog port without a Flex Cargo edge (127, 633–660). Translation Category apply/list/read/progress also reach concrete Taxonomy owner APIs in [owner](../../../../apps/server/src/services/flex_attached_translation_owner.rs) and [progress](../../../../apps/server/src/services/flex_attached_translation_progress_owner.rs). | **Open at discovery; implemented after discovery.** A selected generic Flex storage + deletion/tombstone participant and portable native Taxonomy identity/revision/cleanup now cover Product, Blog, direct Category and Translation owner admission. The historical scoped port is not a generic shared-value store. Preserve schema barrier → Category lock → write/receipt/outbox ordering, and cleanup even when tenant Flex is disabled. At discovery the generic global and module term deletes could bypass Flex cleanup. Both now reject Category and require its dedicated lifecycle path; Tag behavior is retained. The polymorphic storage has no donor FK, so explicit cleanup and the PostgreSQL orphan/tombstone rollback scenario remain essential. |
| **P1 Accounting ↔ Flex (document annotations)** | [host adapter](../../../../apps/server/src/services/flex_attached_values.rs#L382) invokes concrete [AccountingDocument](../../rustok-accounting/src/services/document_fields.rs) read/update/clear (also 852–873, 908–922). Accounting owns `accounting_document_fields`, journal identity and posted-document annotations, not Flex localized storage. Host obtains generic Flex schema lease before write. No annotation contract in [Accounting ports](../../rustok-accounting/ports/src/lib.rs); posting/journal ports already exist. | **Open at discovery; selected native cutover implemented.** Accounting consumes the generic Flex schema transaction port and owns annotations; the host selects one Accounting annotation read/update/clear/editor participant. Preserve immutable journal accounting facts, actor attribution, bounded locale/data limits and fail-closed Accounting+Flex admission. Digital Keys supplier-workspace [GraphQL adapter](../../rustok-digital-key/admin/src/transport/graphql_adapter.rs) reads/edits `accounting.document` through Flex; [HTTP capability flags](../../rustok-digital-key/src/controllers/mod.rs#L293) check both owners. The Next Admin counterpart is `apps/next-admin/packages/digital-key/src/accounting-api.ts`. Both are FFA/permission composition, not a new Digital Keys FBA port. |
| **P1/P2 Definition control plane, all six donors** | [registry bootstrap](../../../../apps/server/src/services/field_definition_registry_bootstrap.rs#L252) adapts four almost parallel SeaORM CRUD services (`user_field_service`, `product_field_service`, `order_field_service`, `topic_field_service`); Accounting/Category use the generic Flex definitions service. [FieldDefinitionService and write admission](../src/registry.rs#L265) reside in Flex root and accept concrete DB/transaction. The public schema read port is already present; schema/definition commands still live in owner/root/host code. | **Open standardization.** Preserve physical historical donor tables and MP-05 cache triggers, but consolidate the owner-neutral create/update/deactivate/reorder operations and selected native schema admission instead of copying CRUD for each new donor. Move storage implementations to their owners or explicit host adapters as appropriate; if needed publish one clean command DTO/contract, not one per type. Prove max-field/count locks, duplicate keys, tenant/donor scope, event/receipt rollback and stale-definition races. At the discovery baseline ordinary Forum prepared outside the transaction; the subsequent value cutover moved preparation inside. Schema-change/write serialization and selected historical definition authority still need the uniform review. |
| **P2 Product ↔ Flex (profile distinction)** | [Product attached values](../../rustok-product/src/services/catalog/attached_values.rs) use the selected Product read/write ports and Product-local `product_attached_localized_values`; Flex schema read/versioned gRPC ports are used for [catalog projection](../../rustok-product/src/services/catalog/projection.rs) and [refresh](../../rustok-product/src/services/flex_schema_projection.rs). Shared native schema mode deliberately reads the historical Product definition table; projected external mode requires a seeded snapshot. [Configured versioned projection reader](../src/versioned_schema_read.rs) reads selected historical `product_field_definitions` plus the revision table. Two host composition paths construct `FlexAttachedFieldReadService` separately ([HTTP/GraphQL](../../../../apps/server/src/services/commerce_provider_runtime.rs#L790), [event startup](../../../../apps/server/src/services/module_event_dispatcher.rs#L1115)). | **Partial; not a new Product storage migration.** Consolidate selected Flex schema binding (honor explicit provider overrides and absence), preserve native transaction profile and separately test projection freshness/remote mode. [Projection load](../../rustok-product/src/services/flex_schema_projection.rs#L104) and [catalog fallback](../../rustok-product/src/services/catalog/projection.rs#L1562) distinguish shared from projected; reject missing schema authority in profiles that require it rather than silently opening another local reader. Product's direct Flex root remains migration-only. |
| **Order ↔ Flex (values closed, schema follow-up)** | [Order](../../rustok-order/src/services/order.rs) ordinary and admitted admin paths now use the scoped selected native localized storage port, and Commerce selected composition wires it. No normal/build Flex owner dependency; dev Flex fixtures remain. Historical schema definitions still have a host CRUD adapter, and direct Tenant default-locale SQL is noted in Order's plan. | **Values migrated** at `1921ce4f7e`: 505 successful Rust tests including PostgreSQL; server/SSR compiled. Do not redo Order value cutover. Revisit only shared definition/locale authority and cross-owner lifecycle under the uniform standard. |
| **P2 Flex ↔ Translation (policy and owner implementation)** | [host registration](../../../../apps/server/src/services/mod.rs#L437) selects neutral `flex/schema_copy`, `flex/standalone_localized_value` and (with Taxonomy) `flex/attached_localized_value`. Translation consumes the shared `rustok-translation-targets` contract, not Flex runtime. Schema and standalone exact owner/progress implementations currently live in host adapters; Category joins concrete Taxonomy calls above. The attached [policy resolver](../src/attached_field_policy.rs#L235) and standalone policy store are root-local types, while the portable attached-policy read trait already exists. | **Neutral cross-owner target contract exists.** Unify selected policy resolution/admission with published read contract where applicable (keep explicit/default provenance, private-by-default classification). Move owner persistence/translation implementation to the correct owner boundary without duplicating neutral target API or inventing an AI-specific API. Category is the only currently registered generic attached Translation donor; do not claim the other five have full Translation value projection support. Verify required owner-specific targets only with real consumers and exact ChangeCursor/revision evidence. |
| **P2 Flex ↔ Tenant / standalone linked entities** | [standalone SeaORM adapter](../../../../apps/server/src/services/flex_standalone_service.rs) originally read Tenant default_locale directly on its transaction; the [independent operation locale](#independent-standalone-operation-locale-2027-01-01) now replaces that authority. The host also owns standalone CRUD (`FlexStandaloneService` root trait); [create_entry](../../../../apps/server/src/services/flex_standalone_service.rs#L540) persists optional entity_type/entity_id pair after shape checks [standalone.rs](../src/standalone.rs#L127). There is no target owner existence/tenant proof or polymorphic owner FK in that entry create path. | **Locale cutover implemented; linked entities open.** Exact independent locale and physical namespace fences retain same-transaction semantics. Clarify whether standalone references are merely opaque annotations or authoritative owner links. If authoritative, require selected owner identity/tenant proof and explicit delete/withdrawal semantics; forbid unknown/foreign targets, don't add arbitrary FKs. The source establishes unverified reference storage, not an observed cross-tenant disclosure. Standalone CRUD is currently a native owner/host concern; publish storage-neutral commands only for real backend consumers. |
| **P2/P3 Docs, Events/cache, composition and lifecycle edges** | [Docs manifest](../../rustok-docs/rustok-module.toml) requires `flex`; [Docs implementation plan](../../rustok-docs/docs/implementation-plan.md) DOCS-04 is in progress. No current Docs direct Flex Cargo import or structured database runtime call found. Flex [events](../src/events.rs), [registry events](../src/registry.rs#L150), shared Events/outbox and [host cache reconciliation](../../../../apps/server/src/services/field_definition_cache_reconciliation.rs#L304) already provide event invalidation + durable database generation. Native Flex migrations share the cache singleton/trigger across historical definition tables. Search/SEO and Starter Flex uses are dev fixture migrations; Distribution retains composition/registry and the real Category cleanup above. | **Planned/legitimate edges distinguished.** Docs should use the public schema/standalone contracts when DOCS-04 actually needs them; don't create empty ports now. Keep shared Event envelopes and schema DDL as existing neutral contracts; no duplicate event port per consumer. Review durable generation read/registration as part of owner consolidation. Graph Index/Search/SEO/AI generic-method matches did not establish direct owner runtime calls; native search and translation adapters should remain selected. Generic shared attached tables lack donor FK; explicit hard-delete/tenant-retention coverage belongs to lifecycle verification. User admin delete and Topic deletion are reversible/deactivation, not evidence of a required destructive cleanup. |

### Verification of this documentation/discovery checkpoint

The focused Flex multilingual and standalone source verifiers, strict Flex owner
layout lint, Cargo-derived FBA table guard and remediation diff/architecture
gate pass. The pre-existing Taxonomy category-Flex source verifier still fails
on the old literal cleanup call shape in `category_delete.rs`; do not treat that
guard as deletion lifecycle evidence until reconciled with the current code and
a real PostgreSQL regression. No Rust/runtime test suite was run for these
documentation-only changes. Inventory counters remain 84 public, 33 root
(3 approved historical migration-only), 33/38 strict reviewed layouts.

### Sequencing

The Forum ordinary value cutover is implemented as the first follow-up to
the audit; source and feature verification distinguish its remaining historical
DDL edge from serving runtime. Runtime verification is tracked in the Forum
owner plan. The audit matrix remains the discovery baseline; the other groups
are not implicitly closed.

1. **Implemented:** Forum ordinary paths, including the import aggregate and
   bounded list, use the existing selected native storage port. See the Forum
   owner plan for passing checks and remaining unrelated regression failures.
2. Close Auth/User and the selected generic Category storage/Taxonomy cleanup
   (including Product and indirect Blog consumers), then Accounting document
   annotations. Use exact owner and provider selection for every native
   transaction; do not add independent transactions or reconstruct values.
3. Align schema/definition authority, Product profile bindings, selected
   Tenant locale, Translation/policy and standalone relation semantics; start
   Docs backend contracts only when its actual database consumer is ready.
4. Refresh a reliable CodeGraph index and re-run this owner and affected
   consumers during the mandatory all-owner second pass. Source and Cargo
   review only is not a completed second-pass certificate.

## Consumer independence boundary

Maintainer clarification (2026-12-25): Flex is a standalone capability used as
a library. It must not contain owner names, owner-specific permission branches,
fixed entity enums, implicit donor defaults or owner table selection in its
serving code. All six current owners declare their persisted entity identity in
their selected module registration hook; external and scaffolded consumers
follow the same contract. Native storage providers accept only the selected
registry and appropriate storage profile. Versioned reads use a selected
projection declaration; client access is restricted to explicit entity and
tenant allowlists. Historical migrations keep the existing table and persisted
identities; do not rewrite installed migrations or reconstruct data.

The existing host adapters for historical definition/value storage and
Translation remain composition adapters, not Flex runtime. Converge them on
the generic owner registration/factory seam without changing established
storage and tenant lifecycle. No additional central Flex administration UI is
required or planned in this work.

Verification checkpoint: 103 Flex unit tests, three portable port tests,
seven native SQLite integration tests and two isolated PostgreSQL 16.13
integration scenarios passed. The arbitrary versioned projection fixture
uses a previously unknown entity key, distinct tenants, explicit table
bindings and rejection of non-dedicated tables. The selected Category
fixture confirms transactional cleanup and deletion tombstone on PostgreSQL.
The locked host profile with Flex, Product, Order, Forum and Accounting
compiled, including the core Auth and selected Taxonomy. The separately
configured Flex gRPC service compiled. The normal/build Cargo graph from
Flex contains none of the six domain runtime packages. The multilingual,
standalone, Taxonomy Category, ADR/docs and FBA table guards passed; targeted
CodeGraph callers were cross-checked, not the full second-pass certificate. The scaffold renderer passed twelve reference tests; the freshly generated headless owner passed two contract tests, its SQLite lifecycle scenario, and its real PostgreSQL lifecycle scenario. The generator aliases produced byte-identical previews, and the generated normal/build graph contains no Flex runtime.

## Uniform donor conformity queue

Target is the [uniform attached donor standard](./README.md#uniform-attached-donor-standard),
clarified in the owning ADR. The following is the live work queue, not a
replacement for the historical CodeGraph evidence above. Automation/Workflow
remain excluded. No donor is marked conformant solely because Cargo is green.

| Donor / shared capability | Implemented | Remaining to certify |
| --- | --- | --- |
| User / Auth | Historical definition adapter and canonical command DTO; migration-only root. Selected scoped User localized participant; owner merge/readback/clear, ordinary and Flex-admitted commands, GraphQL snapshot. | SQLite and real PostgreSQL selected-scope, readback and rollback scenarios passed; locked production Forum/Flex server check passed. Selected schema-definition authority and Tenant locale as appropriate. Account deactivation retains values; no mounted hard-delete path found. |
| Product | Product-owned selected value ports; historical definition adapter; [selected public schema composition](#selected-product-attached-schema-composition-2027-01-01) for contextual native reads. | Separate seeded versioned projection, freshness, lifecycle and remote acceptance remain open; preserve native transaction authority. |
| Order | Selected native ordinary/admin storage; historical definition adapter. | Schema authority/fence, selected tenant locale, uniform provider/error and deletion evidence. |
| Forum Topic | Selected native ordinary/admin/import/detail/batch path; historical definition adapter. | Selected schema authority and race verification; do not redo value cutover. |
| Taxonomy Category | Generic definitions; selected generic Flex storage and selected Taxonomy native identity/revision ports; same cleanup for Product leaf, Blog module and global Category, including disabled Flex data. Direct generic Category deletion refused. Translation uses selected Taxonomy revision/inventory. | SQLite and real PostgreSQL scoped value, rollback, global/module/leaf delete and tombstone scenarios passed; Product/Blog/Taxonomy/Flex server profile compiled; 31 Category hierarchy and presentation/Media regression tests passed. Specialized Flex Translation operations remain owner-composed; shared definition authority and selected Tenant locale are follow-up. |
| Accounting document | Generic definitions through selected Flex schema transaction authority; owner-local values and selected Accounting read/update/clear/editor port with exact scope, locale and attribution. | 37 native tests and 3 real PostgreSQL cases passed, including definition contention, rollback and immutable journal; locked Flex/Accounting/Digital Keys server profile compiled; shared definition command authority and selected Tenant locale remain follow-up. |
| Shared definition control plane | Canonical command DTOs and active limit; one historical compatibility implementation; bounded active reads and shared generation fence; [selected administrative directory](#selected-administrative-definition-directory-2027-01-01) including inactive rows. | [Receipt-bound selected create](#selected-receipt-bound-definition-create-2027-01-01), [update/reactivation with CAS](#selected-receipt-bound-definition-update-2027-01-01) and [deactivate/reorder with exact CAS](#selected-receipt-bound-definition-deactivate-and-reorder-2027-01-01) implemented. End-to-end schema-race and full-profile acceptance for all six donors remain separate. |
| Shared policy, Translation, Tenant | Existing policy read and neutral Translation target contracts; [independent standalone operation locale](#independent-standalone-operation-locale-2027-01-01) and registered generic-donor admission validate canonical independent locales. | Selected locale authority for historical donor operations, mandatory dynamic language and locale lifecycle acceptance below, uniform policy/read/cleanup lifecycle and standalone link semantics remain open. |
| Scaffolding | Explicit headless native --with-flex <Resource> profile, generated owner transaction operations and selected registry/admission/value bindings; default remains Flex-free. | Verify generated reference SQLite/PostgreSQL and selected host. Generic values GraphQL, separate deployment and additional UI scaffolding are optional future profiles only when an actual consumer needs them; no central Flex UI prerequisite. Historical host adapter retirement and Translation lifecycle evidence remain open. No invented registrations. |
| Final conformity | CodeGraph/source/Cargo inventory baseline and documented standard. | All six actual donors plus appropriate indirect consumers through the second graph pass; refresh complete graph index, update table and source guards, confirm uniform tests. |

### Registered native scaffold checkpoint

The generator accepts an explicit permission resource with --with-flex, only
for the native headless persisted owner profile. It emits no Flex dependency
or registration in the default profile. FlexDonorRegistry collects selected
module declarations; the generated owner receives the selected generic
value and transaction admission providers. The host admission uses the
selected native Tenant locale policy transaction projection with the existing
parent and lifecycle fence, not a separate cached read. Generic definition
registration and schema admission use the same descriptor. Generic values
GraphQL, independent RecordPort/FFA and Translation target extension parity
are still open. Evidence must distinguish generated fixture admission from
actual mounted host admission.

### Mandatory dynamic language and locale lifecycle acceptance

Status: **open**. Scoped owner and PostgreSQL tests already exercise actual
localized values, exact-locale patches, fallback, rollback and integrity.
They do not certify the new [Channel-owned language policy](../../../../DECISIONS/2027-01-01-channel-owned-language-policy.md).
The existing mounted attached and standalone transaction admissions use
Tenant language authority; retain their failure, rollback and replay evidence
but migrate their selection to neutral operation context. Shared runtime
locale validation rejects stored unknown provenance; historical repair and
retention remain independent of display and authoring.

- Establish two isolated projects and multiple channels in one project with
  disjoint/overlapping enabled languages and independent defaults. Enable a
  previously absent script/region locale (for example `sr-Latn-RS`) through
  the authorized Channel command while running. Verify Channel generation,
  bounded refresh, and no change to other channels or Tenant identity.

- Exercise all six actual donors (User, Product, Order, Forum Topic, Taxonomy
  Category, Accounting Document) and the generated donor: add definition
  labels/descriptions, create/update/read a localized value via the selected
  public owner/Flex ports and mounted GraphQL, then test exact read and display
  fallback independently. Shared values and existing locale rows must remain
  unchanged, missing translations must not create rows, and owner revisions,
  journal facts and receipts must follow their documented semantics.
- Change the default and configured fallback, disable and re-enable the new
  language. Check exact channel-scoped authoring against the selected live
  Channel authority, including stale cache and concurrent mutation. Reject
  invalid/unknown/disabled locales for fresh scoped authoring; preserve
  historical stored rows, receipts and authorized cleanup. Check that an
  independent explicit-locale translation operation does not acquire a
  publication grant or require a Tenant language whitelist.
- Verify one-, two- and three-language channels, including an identity
  absent from the other channels, and prove selected delivery language,
  default and fallback on real mounted routes. The [Channel owner plan](../../rustok-channel/docs/implementation-plan.md#channel-language-policy-gap)
  and [platform cutover](../../../../docs/research/fluid-backend-architecture-unified-plan.md#channel-language-ownership-cutover)
  track remaining implementation. Migrate the separate Commerce URL validator
  from its DB-only Tenant owner call as part of the same cutover.
- Verify the selected Channel language projection and mounted GraphQL shapes
  in both Next and Leptos FFA clients where applicable. Definition-label and
  Translation progress inventory remain owner-local, without publication
  authorization inferred from an inventory row.
- Record real PostgreSQL and runtime/transport test results and any unsupported
  profiles individually in this queue. A green Cargo build, static source
  guard, or a hard-coded existing locale fixture is not acceptance evidence.

Definition standard checkpoint (2026-12-24): the four historical services
now expand one adapter and alias the canonical create/update DTOs. Generic
and historical definition mutation share the generation fence and active-field
capacity; active schema reads are bounded, and the generic Translation schema
loader delegates to the same owner query. Definition event persistence delegates
to one Flex helper. No Cargo edge or DDL identity changed. Evidence: 103 Flex
unit tests and five generic definition integration tests passed, including
reactivation at capacity, malformed overflow refusal and event rollback. The
PostgreSQL 16.13 generic Category scenario passed with simultaneous create and
reactivation competing for one remaining slot. A scoped SQLite harness (under
the main target) compiled the actual host compatibility macro and all four
historical model adapters; all four CRUD, capacity, reactivation, reorder,
tenant isolation and overflow scenarios passed. Full cold server unit-suite
code generation was stopped in favor of this focused verification and the
locked production server check (`mod-forum,mod-flex`, passed in 10m01s).
The xtask scaffold metadata/guide and no-fake-dependency regression passed.
Source/multilingual/standalone, documentation, ADR and locked FBA inventory
guards passed. The separate
Taxonomy CAT-4 source guard still expects an older cleanup call spelling; its
selected cleanup/lifecycle review remains open. CodeGraph caller queries
identified the registry and host adapters, but the existing incomplete index
does not certify the second pass.

## Platform donor rule

Backend capability rule (maintainer clarification, 2026-12-24): a donor
registers its entity type and consumes the selected Flex backend contracts
for definitions, validation, and values without requiring a frontend or
GraphQL session. GraphQL is the FFA adapter exposing the admitted owner
operations, never an inter-module transport. The donor remains the owner of
its aggregate, tenant identity, domain invariants, and write transaction; Flex
owns extension schema/value semantics and declared storage participants. A
new Digital Case, Product, Blog, Docs, or other donor must be able to reuse
this onboarding path without a new per-module custom-field engine. Do not
invent donor registrations for modules without an actual field consumer.

Flex support is explicit product opt-in. A metadata/JSON column is not an extension contract by
itself. A new module should need only a bounded registration/storage adapter, permissions and its
owner write/read integration. It must not rebuild field definitions, type validation, localized
attached values, cache invalidation, generic transport or schema-builder behavior.

The target onboarding contract is intentionally small:

```text
entity registration
  + tenant/entity identity
  + owner payload/storage adapter
  + permissions
  = Flex definitions + values + validation + localization + generic admin rendering
```

If onboarding a donor requires a second module-specific custom-field engine, Flex has failed its
platform responsibility and the common capability must be improved instead.

Critical domain invariants remain normalized even on Flex-enabled donors. Flex must never become the
source of truth for price, SKU, payment/inventory/ledger state, route identity, moderation lifecycle
or other owner-critical fields.

## Attached Translation revision and change contract

The attached Translation projection has one resource-revision source of truth:

- `flex_attached_translation_resource_state` owns the durable per-resource monotonic revision;
- active snapshots and active ChangeCursor rows expose the same `attached:N` token;
- exact localized-value writes and Translation-relevant schema mutations feed the same owner state;
- one database transaction advances one resource at most once, even when several rows or OLD/NEW
  schema fan-out paths are involved;
- field-definition UPDATE/DELETE captures OLD affected resources before FK cascades and NEW affected
  resources after cascades;
- migration backfill establishes current state without fabricating historical change events;
- Category hard delete emits the final same-transaction `deleted` tombstone and removes active state;
- list/read snapshot composition reads schema, donor existence, localized values and durable
  `attached:N` evidence from one PostgreSQL repeatable-read snapshot;
- aggregate progress reads those same durable resource revisions in one PostgreSQL repeatable-read
  snapshot and fails closed outside PostgreSQL rather than synthesizing another revision source;
- apply keeps the schema-generation barrier plus Taxonomy owner lock, performs the owner mutation,
  then observes the Flex-owned revision inside the same write transaction;
- the registered neutral provider delegates all read/apply/progress/change behavior to those owner
  contracts and does not reconstruct state in the host;
- no hash derived from Taxonomy revision/schema, host-side counter, polling reconstruction or dual
  revision/provider path is allowed.

The durable journal migration is `ExpandContract / PreActivation`. Revision cutover and provider
activation are complete at source level; the remaining gate is retained PostgreSQL/concurrency/
recovery evidence on the registered provider.

## Attached field governance policy

Classification and AI-export admission are a separate governance plane from donor definitions and
translated content:

- `flex_attached_field_policies` is keyed by tenant + namespaced entity type + stable field key;
- there is deliberately no FK to `flex_attached_field_definitions`, so legacy donors with their own
  definition tables can converge on the same policy contract;
- `FlexDataClassification` is typed in Flex and maps exhaustively to the neutral Translation
  classification contract;
- every policy resolver returns a value for every requested field; an absent row resolves to
  `tenant_private` with AI export denied;
- explicit `ai_export_allowed=true` is rejected for `secret` and `immutable_transaction`;
- reads validate explicit policy before it can influence a Translation descriptor;
- the database-backed store exposes bounded resolve/upsert/delete APIs so owner/admin adapters do not
  bypass the policy contract with direct SQL;
- effective policy resolution carries explicit/default provenance so admin tooling can distinguish a
  reviewed row from the fail-closed fallback;
- the owner-owned GraphQL query lists policy only for field keys supplied by the registered donor
  definition service, while set/reset mutations require `flex_schemas:update` and validate the target
  field against that same registry before changing policy;
- the registered attached Translation provider is decorated at host composition with the policy
  resolver; list/progress/change and donor apply semantics remain delegated to the existing provider;
- policy changes do not manufacture content revisions or ChangeCursor entries. Consumers must treat
  classification/export admission as live governance metadata and re-read it at export time.

No permissive seed/backfill is created. Existing dynamic fields therefore remain fail-closed until an
owner explicitly writes reviewed policy.

## Cache convergence

The field-definition cache is byte-weighted and keeps the local EventBus consumer as a low-latency
exact-invalidation path. Durable convergence is source-complete:

- `flex_field_definition_cache_generation` is a singleton database generation;
- transaction-local database triggers advance it for every INSERT/UPDATE/DELETE on the registered
  definition stores, including generic attached definitions used by `taxonomy.category`;
- Flex owns `m20260716_000000_create_field_definition_cache_generation`; owner trigger migrations
  depend on the shared generation before installing their triggers. MP-05 keeps the canonical DDL
  inside the consolidated Flex package. Auth, Product and Commerce use only the `migrations`
  feature for this historic prerequisite; Order and Forum retain actual attached-value runtime
  collaborations. The migration-only classification is checked separately from portable FBA.
- every serving runtime reads the durable generation, clears the complete cache before marking the
  generation applied, polls every five seconds and repeats the clear on advancement;
- database read failure or generation regression clears the process cache, leaves readiness failed,
  terminates the worker iteration and relies on the supervisor to retry without lowering the applied
  generation;
- task liveness and durable recovery readiness are separate: repeated initialization preserves a
  live degraded supervisor while the critical runtime guardrail checks `is_ready()`;
- the process-local consumer remains restartable/abort-on-drop and full-clears on local lag.

The cache evidence is source-complete but is not compiled or database verified until the permanent
cache workflow passes its compiled and PostgreSQL jobs on one revision.

## FFA/FBA boundary

- FFA status: `not_started`
- FBA status: `boundary_ready`
- Structural shape: `no_ui_boundary`
- Capability runtime is manifest-composed through `FlexModule` and `[provides.graphql]`; it has no
  donor-specific module-owned UI or FBA provider port.
- `node scripts/verify/verify-flex-multilingual-contract.mjs` locks the multilingual storage and
  owner-boundary contract.

## Open results

1. **Collect retained evidence for the registered `taxonomy.category` attached Translation provider.**
   Exercise the already-registered neutral provider against PostgreSQL without introducing a test-only
   owner path.
   **Depends on:** the merged durable ChangeCursor/state, `attached:N` snapshot cutover and provider
   composition.
   **Done when:** retained evidence covers migration/backfill, concurrent resource/source/target CAS,
   idempotent replay, aggregate-progress stability, schema OLD/NEW fan-out, hard-delete tombstones and
   bounded change-cursor recovery on one revision. Until then readiness remains `blocked` even though
   provider status is `registered`.

2. **Verify the reusable attached-field classification/export policy before enabling machine translation.**
   Source implementation is present: typed Flex policy, fail-closed resolution with provenance, safe
   persistence mutation API, owner-owned RBAC GraphQL query/set/reset surface, persistence migration,
   and live Translation descriptor decoration are wired without donor-specific hard-coding. No
   permissive policy is seeded.
   **Depends on:** review/compile/database and GraphQL RBAC evidence for the reusable Flex policy rather
   than a donor-specific field-definition change.
   **Done when:** retained evidence proves an explicit safe policy can admit AI export, forbidden
   classifications cannot, missing/reset policy remains fail-closed and visibly non-explicit,
   unauthorized policy mutation is rejected, unknown donor field keys cannot be configured, and
   `taxonomy.category` composition reads the same policy plane without changing content
   revision/ChangeCursor behavior.

3. **Reduce remaining donor onboarding plumbing using `taxonomy.category` as the reference.** Existing
   Topic and older donor adapters should converge on the generic attached definition/value contract
   where behavior is reusable instead of preserving donor-specific service stacks.
   **Depends on:** the active generic Category donor and existing registry/GraphQL/runtime contracts.
   **Done when:** a new demonstrated donor can opt in through one bounded adapter without copying
   field-definition, localization, change/revision or transport machinery.

4. **Preserve the Topic extension boundary.** Keep `topic` attached fields as optional extension data
   and prevent Flex schemas from becoming a substitute for Forum normalized state.
   **Depends on:** Forum Topic write/read adapters and the common donor contract.
   **Done when:** Topic custom fields roundtrip through the same generic Flex semantics as other
   donors, critical Forum fields are neither writable nor shadowable through Flex, and no Forum-only
   custom-field engine exists.

5. **Close standalone Translation exact-owner parity.** Standalone Flex localized values must expose
   the same owner-safe exact source/target, revision, progress and bounded-change semantics before a
   standalone localized-value Translation target can be activated.
   **Depends on:** canonical standalone parallel localized storage and owner service.
   **Done when:** standalone authoring never seeds from fallback/default locale, arbitrary JSON is not
   exposed as copy, and the provider uses one durable owner revision/change contract.

6. **Execute durable field-cache recovery evidence.** Run the source-complete SQLite owner matrix,
   PostgreSQL transaction/concurrency/replay test and two-replica server outage/regression recovery
   test on one reconciled `main` revision, then fix every format, compile, test or Clippy failure.
   **Depends on:** the permanent cache workflow or another Rust 1.96 environment with PostgreSQL 17.
   **Done when:** compiled and PostgreSQL jobs pass on the same revision and the result is recorded
   without copying raw logs.

7. **Finish the owner transport extraction with targeted runtime evidence.** Remove remaining
   server Flex artifacts beyond allowed SeaORM/bootstrap/composition adapters and run targeted
   owner-root GraphQL/REST tests when compilation evidence is available.
   **Depends on:** host-composed `FlexGraphqlRuntime` and targeted test fixtures.
   **Done when:** server holds only allowed adapters and owner-owned roots execute with persistence,
   RBAC, errors, events and cache invalidation.

8. **Close attached and standalone migration and exact-authoring verification.** Verify localized
   value backfill/cleanup, PATCH merges, tenant scoping, schema validation, donor read/write paths,
   attached Translation revision/change behavior and standalone schema/entry roundtrips against
   production persistence.
   **Depends on:** donor migrations, standalone SeaORM adapter and compiled integration fixtures.
   **Done when:** no runtime reads inline localized payload as canonical, a localized update never
   copies another locale into its target, all live donors retain their data and integration evidence
   is stable.

   **Core hardening checkpoint (2026-12-25):** common definition validation for
   all persistence adapters and selected active reads, merged candidate admission,
   finite/type-compatible rules, bounded patterns/data/options/text maps, strict
   object inputs, unique multi-select, safe link schemes, canonical dates and exact
   integer token policy. Under normal schema edits, incompatible scope/type/rule
   changes require explicit migration; archived values must survive ordinary
   updates in their original scope. The accepted bounds and evolution rules are
   in [Guardrails](README.md#5-guardrails). Evidence: 442 core/Flex library tests,
   10 SQLite integration tests and four isolated PostgreSQL 16.13 scenarios
   passed, including schema-generation/outbox rollback and archive/reactivation.
   FBA dependency table and documentation/contract guards passed.
   The server library and standalone policy PostgreSQL test target compile with
   Flex/Product/Order/Forum/Accounting enabled; the full host PostgreSQL scenario
   was not executed in this batch.
   **Checked evolution checkpoint (2026-12-25):** selected Flex-owned and
   standalone storage support explicit checked constraint changes, bounded
   exact-row proof under the mutation fence, and strict unknown-rule/option
   JSON decoding. Evidence: 445 library tests, 10 SQLite integration tests,
   4 isolated Flex PostgreSQL scenarios (including archived/foreign locale,
   repair/retry and competing write), 103 scaffold tests and 4 generated-owner
   tests (including real PostgreSQL). Generated native owner uses the selected
   declaration and has no normal/build Flex runtime edge. Server library and
   standalone PostgreSQL test target compile; entire mounted standalone
   PostgreSQL scenario has not been executed. FBA counts unchanged.
   **Control recheck:** protect required-default removal and conflicting legacy
   scope copies; clear equal legacy duplicates only after successful normalization.
   Attached online scans use stable ID keysets so concurrent tombstone deletion
   cannot skip later rows. Native replacement helpers are transaction-only and
   reject malformed payloads before any storage mutation. Standalone normal
   projections exclude archived/unknown/wrong-scope values without erasing rows.
   Evidence: 449 core/Flex library tests, 10 SQLite integration tests, four
   isolated Flex PostgreSQL scenarios (including second-page violations and
   malformed replacement rollback), 103 scaffold tests, four generated-owner
   tests, and **five executed server PostgreSQL tests** across standalone policy,
   standalone value and schema-copy Translation targets. The server checks
   included the real migration fixture, permissions, live archive projection,
   checked schema evolution, multiple replicas, and logical slot isolation.
   Total: 575 distinct passing tests; 10 actual PostgreSQL tests. Contract,
   docs, ADR, FBA table and attached/service dependency graph checks passed.
   **Owner integration review (2026-12-25):** explicit attached reads admit
   only the selected preferred and fallback locales; active-value responses
   exclude unrelated owner metadata, archived values and wrong-scope copies.
   Historical inline duplicates normalize only when equal. All selected native
   attached replacements verify actual exact-localized content, not only proof
   identity or field membership; cleanup rejects a successful proof if any
   values survive. Auth rejects explicit undeclared custom-field keys even
   with no active schema. Order and Forum normalize localized-only legacy
   copies without preserving stale inline data; Accounting preserves omitted
   localized updates and returns typed unknown-field validation.
   **Executed evidence:** 1,510 passing library tests (core, Flex, ports and
   all six owner modules), 44 owner integration tests, two additional native
   PostgreSQL library scenarios, and one selected Forum–Taxonomy distribution
   locale regression: 1,557 distinct passing tests, including eight isolated
   real PostgreSQL 16.13 scenarios. Tested replacement/cleanup proof corruption,
   exact and fallback locale isolation, conflicting/equal legacy copies,
   rollback, Product schema projection and migration, Category storage and
   Accounting posted-journal preservation. The Forum category locale regression
   now runs against the selected Taxonomy adapter instead of its detached
   no-op fixture; the existing Auth JWT regression respects terminal shutdown
   without changing production security behavior. Nine Flex source-boundary
   tests, documentation/ADR/contract guards, and the FBA contract-table
   guard passed. CodeGraph caller traces were cross-checked against source.
   Other ignored PostgreSQL suites outside this Flex scope and the full mounted
   server suite were not executed in this batch; no full second-pass
   certification or complete owner-local evolution claim is made.
   **Owner write fencing (2026-12-25):** historical Product, Order and Forum
   ordinary and explicit Flex writes (including both Forum aggregate import
   entrypoints, reply-branch Fork and Split) observe the shared native
   generation before loading the active schema and verify it under a shared
   fence at the end of their transaction.
   The same reusable native core primitive implements Flex's exclusive
   definition mutation lock; no runtime Flex dependency is added to historical
   owners. Unlike globally locking before admission, the optimistic strategy
   avoids reversing tenant, category, policy and aggregate lock order and allows
   concurrent value writers to confirm together. Stale writes fail closed and
   all values, revisions and outbox effects roll back. Product's projected
   profile verifies the local projection revision in the same way, not remote
   atomicity. The definition generation singleton is required even when there
   are no active definitions; detached fixtures install the prerequisite.
   Fork/Split create their own schema defaults, refuse missing required
   values or unavailable localized providers, and never implicitly copy the
   source's custom field values. Exact operation replay retains its previous
   receipt. Omitted Product and Forum create metadata now defaults to an empty
   object while explicit malformed values remain rejected.
   **Executed evidence:** 1,587 library tests, 67 distinct owner/contract
   integration tests (including the isolated native PostgreSQL regressions)
   and one downstream Payment/Order consumer regression passed, for 1,655
   distinct runtime tests in this batch. Eleven actual PostgreSQL test
   functions passed, including witnessed concurrent schema changes in Order,
   Forum, Product shared and projected profiles, and parallel shared commit
   fences blocking an exclusive schema editor. Product uses the real owner
   migrations, receipts and outbox. Forum Fork/Split tests prove default
   persistence, missing-provider rollback, and unchanged source values.
   The fork audit compares exact source body history and latest relation
   mappings, not outdated hard-coded revision counts. Twelve source guards,
   documentation/ADR/contract checks and the FBA inventory table passed.
   Detached Forum, Commerce and Payment fixtures now install the native
   generation prerequisite; only the selected regression targets were run,
   not the entire workspace or all mounted server profiles. No new business
   dependency edges were added.
   **Outstanding:** owner-local checked evolution still needs owner-provided
   complete stored-value proof under the same schema-generation fence as all
   writers, including archived and exact-language values. Cross-database Product
   evolution needs an explicit distributed policy; neither the local projection
   fence nor a generic value scan can certify remote values. Keep unsupported
   checked evolution fail closed. Review the historical active-schema read
   limits and complete retained-value coverage before enabling that proof.
   **Follow-up:** owner-local verification and intentional type/scope migration
   remain separate work, plus mounted runtime validation and UI parity for
   all existing donor clients. No central
   Flex UI or new per-donor validation engine is implied.

9. **Evolve advanced Flex capability only for demonstrated product needs.** Add future types such as
   Media/reference/rich-text only through the common Flex contract and only with explicit ownership,
   governance, permissions, indexing and documentation decisions.
   **Depends on:** a concrete product requirement and capability review.
   **Done when:** new behavior cannot be mistaken for a replacement of a normalized domain module
   or a shared donor-persistence layer.

## Verification

- `cargo xtask validate-manifest`
- `cargo xtask module validate flex`
- `node scripts/verify/verify-flex-multilingual-contract.mjs`
- `cargo check -p flex --lib`
- `cargo check -p rustok-auth --lib`
- `cargo check -p rustok-product --lib`
- `cargo check -p rustok-commerce --lib`
- `cargo check -p rustok-forum --lib`
- `cargo check -p rustok-server --lib`
- `cargo test -p flex cache_generation --lib`
- `cargo test -p rustok-server field_definition_registry_bootstrap --lib`
- `cargo test -p rustok-server field_definition_cache_generation --lib`
- `cargo test -p rustok-server --test field_definition_cache_generation_guard`
- `RUSTOK_FLEX_TEST_POSTGRES_URL=postgres://... cargo test -p flex --test postgres_cache_generation -- --ignored --nocapture --test-threads=1`

The repository owner runs tests for the current attached Translation rollout. A PR that intentionally
skips local test execution must still complete source-level policy, diff, ownership and migration
review before merge and must not claim runtime evidence that was not executed.

## References

- [Translation implementation plan](../../../../docs/modules/translation-implementation-plan.md)
- [Taxonomy Category + Flex platform plan](../../../../docs/architecture/taxonomy-flex-category-platform-plan.md)
- [Taxonomy/Flex ownership ADR](../../../../DECISIONS/2026-08-22-taxonomy-category-flex-ownership.md)
- [Host cache contract inventory](../../rustok-cache/docs/host-cache-inventory.md)
- [Cache capability implementation plan](../../rustok-cache/docs/implementation-plan.md)

## Change rules

1. Flex support is explicit product opt-in; never infer it from a metadata column alone.
2. Keep donor business persistence and attachment relations with their owning module unless a
   generic Flex value store is explicitly the accepted attached-value owner.
3. Keep reusable generation/trigger/revision/change/provider helpers and Flex contracts in this crate;
   owner modules contribute only canonical identity/lifecycle and bounded adapters.
4. Do not create a module-local custom-field definition/validation/localization/transport engine.
   Improve Flex when a donor needs reusable behavior.
5. Flex fields may extend a donor but must not replace normalized owner invariants.
6. Keep server work to composition and concrete persistence/runtime adapters; do not reconstruct Flex
   revision/change semantics in the host.
7. Dynamic attached-field AI export stays denied unless an explicit valid Flex policy allows it;
   absence and invalid policy are never permissive fallbacks.
8. Update the canonical Flex README, implementation plan, donor docs and relevant central ownership
   documentation with a capability contract change.
9. Before completion, remove superseded names/paths and verify that no deprecated or parallel
   internal contract remains in the touched scope.

## Selected Product attached-schema composition (2027-01-01)

The CodeGraph callers and impact of `FlexAttachedFieldReadService` exposed two
separate host construction paths. They now use the same selected
`FlexAttachedSchemaReadPort` via `select_product_flex_schema` in the host
field-definition registry bootstrap. Explicit local selection or withdrawal
is consulted before a shared slot/default; an unselected Product donor is
refused. The default owner still reads the historical definitions under the
selected donor registry even when optional Flex administration is not enabled.
Already-composed runtimes reject a contradictory explicit schema selection
rather than silently rebuilding or ignoring it.

A public contextual Product detail (including storefront ID/handle/SKU
resolution) now uses that selected reader with the caller budget, validates
the exact tenant and donor response, and fails closed on withdrawal or
provider failure. Hidden storefront products are checked first; the
existing storefront variant bound remains intact. Native owner-local
transaction projections still use the actual co-located generation-fenced
schema, and standalone projected mode still requires seeded versioned state.
These are distinct supported consistency profiles, not alternate live
providers. No stored schema, migration SQL or IDs changed. MP-05 requires
the historical four DDL-only direct root dependencies; they remain in the
locked FBA table (71 / 48 / 102 / 4).

Verification on the local worktree (final HEAD `d001e1c8ff`): the initial
portable Flex and Product unit packet passed 339 tests (4 + 335, three
ignored), followed by the augmented real Commerce SQLite catalog test on the
final source (one passed, 122 filtered). That case verifies selected failure,
explicit withdrawal, hidden and visible storefront behavior, stalled deadline,
and independent seeded projection; the actual final Product consumers compile.
The locked inventory, strict Flex/Product layout, Flex multilingual/standalone
source verifiers, Product runtime smoke and 31 selected Product/Pricing
source regressions passed. The real
`cargo check --locked --offline -j 2 -p rustok-server --no-default-features --features mod-product,mod-flex --lib --test module_surface_boundary_guard --quiet`
passed. The exploratory wider `--tests` check failed only in the unrelated
`blog_comments_schedule_audit_postgres` target because that profile does not
enable `mod-comments`; no wider server test suite or live PostgreSQL/remote
acceptance is claimed. Shared definition commands, versioned projection
refresh/freshness and selected locale remain open.


## Selected administrative definition directory (2027-01-01)

CodeGraph traced `FieldDefRegistry`, `FieldDefinitionService` and
`list_field_definitions_with_cache` from the mounted Flex GraphQL queries
and both existing storage profiles. Those public list/find and attached
policy-directory observations now consume `FlexDefinitionReadPort` from
the existing portable Flex package. This is the full administrative
directory (active plus retained inactive rows), not a replacement for
the active schema or native transaction lease. The existing bounded
500-row limit is defined once in ports. A response binds the exact
tenant, donor and lookup (including an absent point read), rejects
duplicate identities/keys, overflow and unordered results.

The native implementation reuses the selected registry and its existing
historical/generic adapters and generation-aware cache. The actual host
can select an explicit reader or withdraw it; an explicit None is not an
empty directory and never triggers SQL or cache fallback. The mounted
adapter retains donor and tenant RBAC/activation checks and bounds each
selected provider call by the caller budget. The owner-side policy
mutation precondition still validates against native definition authority;
an administrative observation is not write admission. Existing create,
reactivate, deactivate, reorder, generation-lock and Outbox semantics
remain unchanged; no DDL or new owner roots. The selected portable write
command and its operation identity/rollback evidence are separate next
steps, not claimed by this read cut.

Verification: 110 native Flex unit tests, 7 SQLite generic definition
tests and 6 portable tests passed (one ignored). New evidence includes
actual generic Category storage, retained inactive rows, exact point
scope, foreign and missing donor, bounded selected withdrawal/foreign/
stalled response, and immutable empty observation. The historical Product
integration target uses its real registry and schema and compiled without
execution. Locked server profile `mod-product,mod-flex`, boundary guard
target and `selected_flex_definition_directory` compiled successfully.
Flex multilingual/standalone guards, strict Flex layout and locked FBA
table passed (71 owners / 48 ports / 102 public edges / 4 MP-05 DDL-only).
The Workspace-wide Workflow layout still has its separate existing
runtime-feature blocker. No live PostgreSQL, historical integration
execution, cross-profile full donor acceptance or complete CodeGraph
second-round claim.


## Selected receipt-bound definition create (2027-01-01)

The shared field type, validation rule and select option now live in the
existing neutral `rustok-api::field_schema`; Core reexports the identical
types and remains the schema-validation authority. The canonical create and
update command DTOs are defined once inside Flex ports; historical adapter
aliases refer to the same Rust types. The first actual write operation is
`FlexDefinitionCreatePort` (no remote transport claim).

Mounted GraphQL creation requires a stable caller idempotency key; the
Next and Leptos Accounting field-creation actions use the same stable
donor/field-key identity. The selected host may supply another port or
explicitly withdraw it. The portable request binds tenant, donor, human
actor and derived operation identity; the owner rechecks the declared
donor, capability and optional owner Manage permission against authenticated
claims before acquiring the actual owner transaction. The native historical
and generic adapters now expose their one create executor under the same
tenant admission and shared generation lock; direct detached owner callers
reuse that implementation, not a second storage path.

The new Flex-owned `m20270101_000001_add_flex_definition_command_receipts`
adds a tenant/operation-keyed immutable receipt. A replay observes the
receipt under the original selected owner admission and generation fence
before any mutation; a reused key with different actor/donor/command
conflicts. First execution inserts the exact definition and Outbox event
using the existing native adapter, checks the returned scope and effect,
then writes the receipt in that same transaction before commit. A receipt
failure rolls back the definition and event; historical replay retains its
original view after later deactivation. The selected consumer rejects a
substituted or missing result and bounds its deadline; a timed-out command
can only safely be retried with the same operation identity. No old DDL
identities or service-root edges changed. Independent receipt retention/
tenant teardown and remote acceptance remain separate.

The subsequent [update/reactivation cut](#selected-receipt-bound-definition-update-2027-01-01)
uses the same tagged journal and original generation-fenced owner transaction.
The later [deactivate and reorder cut](#selected-receipt-bound-definition-deactivate-and-reorder-2027-01-01)
uses that same authority without a transport-only idempotency flag or
second storage executor.

Verification at local HEAD `d001e1c8ff` plus the worktree: final
7 portable, 111 native Flex unit and 10 real SQLite generic definition
tests passed (128 distinct Rust cases; one ignored). The actual Category
create/replay, retained snapshot after deactivation, changed command/actor
conflict, receipt insert failure/Outbox rollback and exact retry passed.
The declared Accounting donor refused missing Manage before effects and
on replay. Selected provider withdrawal, substituted proof and deadline
regressions passed. Both targeted source-only Flex boundary tests ran
successfully. Locked production `mod-product,mod-flex` server and historical
Product create/replay integration fixture compiled; that server fixture
was not executed. Leptos Digital Keys SSR and scoped Next-admin TypeScript
checks passed; both UI call sites carry the same stable create key. Strict
Flex FBA, locked table, multilingual/standalone and Digital Keys UI source
guards passed. Receipt records use tagged text (not a separately normalized
JSONB payload) to preserve historical values and future command kinds.
No live PostgreSQL or remote evidence claimed.


## Selected receipt-bound definition update (2027-01-01)

CodeGraph traced the mounted update through the registry and both definition
storage adapters. `FlexDefinitionUpdatePort` and the native command authority
now share the create receipt journal and original tenant/donor admission,
authenticated permission check, operation identity, exact tagged receipt and
commit/rollback protocol. No additional DDL or native dependency is introduced.

The complete persisted portable view supplies an opaque canonical SHA-256
revision (including the exact identity, data and persisted timestamps). The
GraphQL definition object exposes `revision`; update/reactivation requires
the caller's stable idempotency key and `expectedRevision`. The actual owner
holds its original generation and row locks; replay is checked before any
live predecessor read. A new request compares its expected revision against
the locked persisted view before invoking the existing mutation, including
the existing reactivation capacity and retained-value verification. Native
update/deactivate/reorder advance the persisted definition timestamp
strictly at database microsecond precision, including when the wall clock
is behind, so the same content cannot revive a stale token. Created and
updated receipt views are read back from the actual original transaction.
The update receipt binds the entire predecessor and result, operation,
actor, donor, requested patch and exact Outbox event. Reuse of a create
operation identity for update conflicts. Successful exact update replay
returns the original before/after observation even after later changes.

Explicit withdrawal and malformed/foreign/stalled provider calls fail
closed. Existing update UI/API callers must carry the revision and stable
key; current paired Accounting UI only calls creation, so no divergent
update client was introduced. The subsequent deactivate and reorder cut retains the native implementations
and reuses the receipt/CAS discipline.

Verification at local HEAD `d001e1c8ff` plus worktree: 8 portable,
113 native Flex unit and 12 actual SQLite generic definition tests passed
(133 distinct Rust cases; one ignored). The supplemented ABA regression
passed again after restoring the same content through deactivate/reactivate:
the earlier revision remains stale. Tests prove CAS before effects, exact
historical replay, cross-kind operation conflict, update receipt insert
failure rolling back row and Outbox, Accounting Manage before both first
execution and replay, withdrawal, substituted predecessor and bounded
deadline. Both affected source-only Flex boundary tests passed; the locked
`mod-product,mod-flex` server, module-surface target and historical Product
create/update/replay fixture compiled (fixture not executed). Flex
multilingual/standalone guards, strict Flex layout and locked FBA inventory
passed. Counts remain 71/48/102/4. No live PostgreSQL or complete donor
conformance claimed.


## Selected receipt-bound definition deactivate and reorder (2027-01-01)

The remaining mounted commands now select `FlexDefinitionDeactivatePort`
and `FlexDefinitionReorderPort` from the existing portable package. Their
native binding is the same `NativeFlexDefinitionCommands` selected by create
and update. Both reuse the tagged tenant/operation receipt journal, native
authorization and admitted generation-fenced transaction, with explicit
withdrawal, bounded deadlines and exact response validation. Historical
and generic adapters expose a single borrowed mutation path; detached
owner wrappers reuse it rather than a competing implementation.

Deactivation requires the exact predecessor revision and returns the
immutable before/after row plus the actual deletion event ID. It changes
only activity and the monotonic revision timestamp, retaining owner values.
Replay is resolved before live predecessor reads and returns that historical
receipt even after a later reactivation. Reorder requires the complete
directory (including inactive rows) and one exact predecessor revision for
each requested ID. Under the selected generation and row locks it refuses
partial, duplicate, foreign, extra or changed members before effects. The
receipt carries the original ordered directory, requested permutation,
persisted rows with exact new positions/revisions, and one actual event ID
per row in requested order. A row's existing `FieldDefinitionUpdated`
envelope is now emitted by the same native executor as the position and
timestamp change, not an invented second event model. This closes the
previous reorder gap where only the current GraphQL instance invalidated
its cache and other consumers had no durable field-change notification.
The existing cache invalidation subscriber consumes these events.
Failure of any row, event or receipt write rolls back the entire batch.
An empty reorder only admits an empty directory and emits no fabricated
event. Exact replay does not perform additional mutations or publish
additional events. The GraphQL API takes complete ordered revision items
and a stable caller operation key; no existing client used the old reorder
or deactivate mutation in the repository. No new DDL or runtime root edges.

Verification at local HEAD `d001e1c8ff` plus worktree: 8 portable,
114 native Flex unit and 14 actual SQLite generic definition tests passed
(136 distinct Rust cases; one ignored). New cases prove selected withdrawal,
invalid deactivation/reorder evidence and bounded deadline; actual Category
deactivation CAS, unauthorized refusal, receipt rollback and historical
replay after reactivation; complete-set reorder with inactive rows,
partial/stale/duplicate refusal, failure of the second Outbox event and
receipt restoring all rows and events, exact replay, and refusal of
a newly added directory member. Both targeted source-only boundary tests
passed, as did Flex multilingual/standalone guards, strict Flex layout and
locked FBA table (71/48/102/4). Locked Product/Flex production server,
module-surface target and historical Product create/update/deactivate/reorder
fixture compiled successfully; the historical integration fixture was not
executed. No new DDL. Live PostgreSQL, remote transport, language lifecycle,
full six-donor behavior and second-round CodeGraph coverage remain separate.


## Selected standalone Tenant locale transaction (2027-01-01)

Historical intermediate checkpoint, superseded by the independent operation locale below. The Tenant transaction port has been removed.

CodeGraph traced eight consumers of `tenant_default_locale_on`: standalone
schema and entry list/find/create/update. The SeaORM host adapter now
consumes the existing `rustok-tenant-ports::TenantLocalePolicyTransactionPort`
on the caller's exact read snapshot or admitted write transaction. REST and
GraphQL use the same host-selected slot as registered generic donor admission;
the host selects it even when no generic donor is present. Explicit withdrawal
takes precedence over a bare binding. Neither consumer reconstructs a Tenant
owner nor reads the Tenant table. The native transaction projection remains
implemented by Tenant. No additional package, event, migration or fallback
executor is introduced.

The shared portable `TenantLocalePolicyProjection::into_validated_policy`
checks exact non-nil Tenant scope and delegates revision/default/duplicate
validation to `rustok_api::LocalePolicy::validate`. An empty, foreign or
disabled-default policy cannot authorize localized writes. Standalone limits
the provider call to five seconds and preserves exact-locale authoring rather
than seeding from a display fallback. Generic admission additionally verifies
the requested enabled locale and its configured fallback. Serving writes
retain the original Tenant parent/module fence; reads retain the existing
snapshot. Detached fixtures explicitly select a provider and seed real
Tenant policy rows. Delete operations that do not read or write localized
copy do not gain a new locale dependency.

Verification at local HEAD `d001e1c8ff` plus worktree: 196 distinct Rust
cases passed (114 Flex unit, 14 Flex SQLite, 8 Flex ports, 26 Tenant unit,
33 Tenant SQLite integration and 1 Tenant ports; two ignored). The native
Tenant transaction case verifies a newly introduced script/region locale
inside the caller transaction, exact foreign-tenant refusal and rollback
to the original policy. The portable regression covers foreign and nil
scope, negative revision, empty policy, duplicate and disabled/mismatched
default. Two source-only server boundary checks, multilingual and standalone
source guards, strict Flex/Tenant layout and locked FBA table passed
(71 owners / 48 ports / 102 public pairs / 4 migration-only pairs).
The locked production `mod-product,mod-flex,mod-taxonomy` server check
with the new `selected_flex_standalone_locale` SQLite fixture, the four
affected Translation PostgreSQL fixture targets and module-surface boundary
target compiled successfully. The new server fixture has no Tenant table;
it checks absence, foreign/malformed policy and selected script/region
locale persistence. It is compile-verified, not an executed server
integration case. The full six-donor language matrix, channel policy,
referenced-entity identity/cleanup, live PostgreSQL and deployed profiles
remain separate.


## Selected attached authoring locale (2027-01-01)

Historical checkpoint superseded for independent attached authoring by the
[Channel language ownership cutover](../../../../docs/research/fluid-backend-architecture-unified-plan.md#channel-language-ownership-cutover).
The previous Tenant language admission described below no longer authorizes
mounted attached writes; standalone remains pending.

CodeGraph traced the mounted attached update through
`FlexAttachedValuesGraphqlAdapter::update_values` and the native Product
owner's receipt-bound write admission. The exact authoring language was
previously passed to the storage participant without current Tenant policy
admission. The shared host helper `admit_exact_locale_on` now checks
`TenantLocalePolicyTransactionPort` on the already admitted transaction.
The existing portable `TenantLocalePolicyProjection::authoring_fallback_for`
validates exact canonical runtime locale, tenant/revision/default proof,
enabled membership and the selected enabled fallback. It is shared with
registered generic-donor admission. Missing, malformed, foreign, disabled
and timed-out providers cannot authorize a new localized write.

Mounted User, Order, Forum Topic, Taxonomy Category and Accounting document
updates acquire the existing Tenant/Modules lifecycle fences (including the
existing Auth user lock order) before consulting the selected provider;
rejection explicitly rolls back before mutation. Embedded Product forwards
the exact locale to its existing transaction-aware admission callback before
locking or mutating the Product row, preserving its receipt/Outbox/schema
generation contract. GraphQL composes the same selected option as standalone
and generic admission. The independent remote Product provider is not
reconstructed by the host; its separate deployment admission remains open.
All-locales clear does not author a language and keeps its existing lifecycle
checks even when the locale provider is withdrawn or a language disabled.
No retained localized rows are implicitly removed or copied into a new
locale. Detached fixtures explicitly select a native policy provider.

Scope: these are mounted Flex attached authoring operations, not every
ordinary donor-specific authoring mutation or display/projection read.
Order's direct display locale SQL, the remaining ordinary Auth/Product/
Forum/Order donor paths, Translation target lifecycle, and the full dynamic
language matrix remain open. The prior Order/Commerce source guard was
stale after the root removal: it now requires all selected lifecycle,
settlement, projection and compensation capabilities in the three checkout
surfaces and prohibits recreating OrderService there.


Verification at local HEAD `d001e1c8ff` plus worktree: **532 distinct Rust
cases passed, five ignored** (114 Flex unit + 14 Flex SQLite + 8 Flex ports
+ 335 Product unit + 26 Tenant unit + 33 Tenant SQLite + 2 Tenant ports).
The Product native callback rejects a disabled authoring locale before
revision or Outbox changes and accepts an all-locales clear without an
authoring locale. The real Tenant transaction proof accepts a newly
introduced script/region locale and refuses the removed locale while the
same transaction is open; rollback restores the old policy. Portable cases
exercise foreign, noncanonical, unknown, disabled and invalid fallback
evidence. Five relevant source-only server boundary tests, Flex multilingual,
standalone and Category donor source guards, strict Flex/Product/Tenant layout
and locked FBA table passed (71/48/102/4). The Category PostgreSQL fixture
now seeds real locale policy rows and verifies withdrawal and disabling
before mutation with historical Arabic data retained; live PostgreSQL is
not claimed.
The locked production server check with `mod-product,mod-flex,mod-order,
mod-forum,mod-accounting` (including Taxonomy) passed; Category attached
and both Category Translation fixtures, standalone Translation policy
fixture, module-surface target and Product schema projection fixture
compiled successfully. These server/remote PostgreSQL fixtures were not
executed locally. No new package, owner-root edge or migration.


## Independent standalone operation locale (2027-01-01)

CodeGraph traced all eight former Tenant transaction reads to the standalone
schema and entry list/find/create/update methods. The root service contract
takes the canonical `RuntimeLocale` explicitly. REST and GraphQL both pass
the operation-specific locale or the host presentation preference using
one shared parser; explicit invalid input is refused. The owner uses that
locale for the exact translation row and display lookup; it does not use a
publication whitelist or seed an edit from another locale. Delete remains
locale-independent. The existing physical namespace and Modules admission,
read snapshot, schema/entry lock order, translation change journal and
event transaction remain authoritative. The native detached path now
explicitly pins the active physical namespace as well.
After the last consumer migrated, the old Tenant authoring transaction
trait, native adapter, unused authoring whitelist helper and former
storefront language adapter/type were removed. Tenant lifecycle and current
owner language read/CAS remain for the coordinated platform migration.
Verification is recorded in the unified FBA plan.
