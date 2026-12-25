# ADR: Taxonomy owns shared Categories; Flex owns runtime custom fields

## Status

Accepted — 2026-08-22

The later [FBA owner ports decision](./2026-11-11-canonical-fba-owner-ports.md)
supersedes donor-attached value authority and cross-owner shared-storage requirements.
Existing attached storage and Translation evidence describe the live migration state.
Flex schema, policy and standalone-entry ownership remains in force.

## Context

The original Taxonomy rollout intentionally started with `TaxonomyTermKind::Tag` and kept category
hierarchy inside Blog, Forum and Product. That was a conservative Phase 1 boundary, but subsequent
product work demonstrated that categories are not domain-local vocabulary: tenants need one shared
category library that can be reused across Forum, Blog, Product and future modules.

The current split duplicates category identity, hierarchy, localized copy, presentation and
Translation ownership across modules. It also creates pressure to implement runtime-defined category
fields independently in each consumer.

RusToK already has a separate shared custom-fields capability, `flex`, whose purpose is to let domain
entities opt in to administrator-defined fields without reimplementing definitions, validation,
localization and transport.

## Decision

### 1. `rustok-taxonomy` becomes the canonical Category owner

Add a first-class `TaxonomyTermKind::Category` with Taxonomy-owned:

- stable locale-independent identity and `canonical_key`;
- tenant plus `global | module` scope;
- localized name, slug, description and aliases;
- shared category hierarchy, ordering and cycle/depth rules;
- canonical category presentation such as icon/color and typed Media references;
- revision/change evidence and Taxonomy Translation ownership.

Consumer modules keep only typed relations/bindings and domain-specific state. Taxonomy does not
receive a generic polymorphic `owner_type/owner_id` attachment table.

This decision **supersedes the category-specific part** of
`DECISIONS/2026-03-29-taxonomy-module-scope-aware-terms.md` and any later plan/guardrail text that
requires Taxonomy to stay flat or pins category hierarchy/translation ownership to Forum, Blog or
Product. The existing Tag route/scope/locale/tenant contracts remain valid and should be reused for
Category where applicable.

### 2. `flex` is the only runtime custom-fields capability

Runtime-defined fields are a platform capability, not a per-module implementation detail. Any domain
entity may opt in through a minimal bounded adapter/registration and its owner storage/permission
contract.

A Flex-enabled module must reuse the common field-definition, type validation, localization,
attached-value, cache, transport and admin schema-builder contracts. Module-local replacements are
not allowed merely because a donor needs a new field type or storage shape; reusable behavior belongs
in Flex.

Flex remains opt-in. The capability runtime and ports are independent of
consumer modules: no fixed donor enum, owner-to-entity lookup, owner permission
special case, or built-in versioned table binding. A selected module declares
its persisted entity key, storage profile, any additional authorization and
optional versioned projection. Existing unqualified identities remain valid
only as explicit trusted declarations. Fields and owner lifecycle must work
without a central Flex UI. Any consumer administration interface is a separate
optional FFA concern.

 A `metadata`/JSON column does not automatically make an entity a donor.
For new native shared-storage donors, the optional --with-flex <Resource>
scaffold profile contributes a bounded namespaced descriptor from its selected
module registration, never from a client request or existing database row.
The host selects the generic storage and admission provider. Admission holds
the Tenant parent and Modules policy fence and reads the selected native
Tenant locale projection within that transaction. Owner writes lock the schema
before the aggregate and verify the returned scope evidence. The headless
native profile is the first executable onboarding route; separate deployment,
mounted values/FFA and Translation target parity remain explicit follow-ups.

Built-in business invariants remain normalized owner fields.

**Uniform donor integration (maintainer clarification, 2026-12-24).** All attached
donors follow the same backend contract, irrespective of domain, physical data
placement or UI client. The normative implementation checklist is the
[Flex donor standard](../crates/modules/flex/docs/README.md#uniform-attached-donor-standard).
New entities opt in through a registered namespaced identity, a selected Flex
schema/policy provider and a bounded owner values adapter; no new per-entity
definition-service stack. The native aggregate owner retains its identity,
authorization, transaction and lifecycle; GraphQL is an FFA adapter and must
never be required for backend-to-backend operations. The historical donor
definition tables and their migration identities may remain under MP-05, but
share the same semantics and must not justify duplicated runtime logic. The
schema generation fence precedes definition row locks; the active-field
capacity applies equally to creation and reactivation.

**Stable runtime schema and value admission (2026-12-25).** Generic, historical
and standalone Flex definitions MUST enforce the same portable shape and
bounded resource policy in the common core before persistence. Schema replacement
or edit MUST validate the merged definition under its mutation fence and MUST NOT
reinterpret existing shared or localized values, narrow their admissible domain,
or silently delete archived values. Incompatible remapping requires an explicit
owner migration with evidence, not an ordinary definition update. Standalone
draft schemas with no entries may be redesigned under the schema lock.
An explicit checked edit may admit narrower value constraints only when the
selected owner can verify every retained exact value under the same mutation
fence, within bounded online work. No value rewrite or cross-owner query is
implicit; immutable identities, storage scope and mandatory-value guarantees
remain protected. Flex-owned attached storage and standalone entries implement
the check; owner-local storage needs its own complete proof.
Native storage mutations are transaction-only; an invalid replacement is never
a clear. Verified scans use stable keysets when hard deletion can remove rows
concurrently, and live reads MUST exclude inactive and wrong-scope values.
Conflicting legacy scope copies require explicit repair rather than silent
overwrite.
The concrete admission bounds, compatibility policy and supported value semantics
are owned by the [Flex guardrails](../crates/modules/flex/docs/README.md#5-guardrails).

### 3. Taxonomy Category opts in to Flex

After the Category owner exists, register `taxonomy.category` as an attached Flex consumer for
administrator-defined extension fields. Canonical Category fields remain Taxonomy-owned built-ins;
Flex stores only extension fields.

### 4. Forum Topic remains an explicit Flex consumer

Forum Topic is intentionally extensible through Flex. Administrators may define optional topic
fields for tenant-specific workflows, classification or presentation without requiring a Forum code
extension.

This does **not** move Forum business invariants into Flex. Topic lifecycle/status, category binding,
route identity, authoring content, moderation state, counters, accepted-solution semantics, access
policy and other Forum-critical state remain normalized Forum-owned fields.

The existing `topic_field_definitions`, `forum_topics.metadata`, attached localized values and
`FieldDefRegistry` registration remain live. Future work should simplify Topic onboarding toward the
same minimal reusable Flex donor adapter used by other consumers, not remove Topic support or build a
Forum-specific custom-field engine.

### 5. Flex owns Translation change evidence for attached extension fields

Translation-facing attached custom-field snapshots are a Flex capability even when the aggregate
identity and lifecycle belong to another module. Flex therefore owns the durable revision and change
semantics for those projected resources; the host may register/re-export the capability but must not
reconstruct mutation tracking or revision rules outside Flex.

For attached Translation resources:

- durable per-resource state and the ordered change journal live in Flex-owned PostgreSQL storage;
- the externally visible resource revision is the stable event-time token `attached:N`;
- one committed database transaction advances a given resource by at most one external revision,
  even when several localized rows or both sides of a schema move are touched;
- exact localized-value mutations and translation-relevant field-definition changes feed the same
  resource journal;
- field-definition UPDATE/DELETE fan-out captures the OLD resource set before FK cascades and the NEW
  resource set after cascades, so schema moves/removals cannot hide affected resource ids;
- an owner hard delete records the final `deleted` tombstone in the same owner transaction, replacing
  any earlier active event for that resource in that transaction;
- ChangeCursor reads are bounded by a captured high-water mark and remain Flex-owned;
- migration backfill may establish current resource state but must not fabricate historical change
  events for mutations that predate the journal.

The journal/state migration is an ExpandContract / PreActivation step. Snapshot revision cutover and
provider activation are separate rollout decisions and must not make the host a second owner of the
same semantics.

## Consequences

Positive:

- one category identity/hierarchy/localization/presentation model can be reused across modules;
- one Translation owner handles canonical category copy;
- one Flex capability extends Categories, Products, Users, Topics, Groups and other explicit donors;
- adding custom fields to a new module becomes adapter work instead of another field engine;
- Forum Topic can support tenant-specific extension without polluting the normalized topic schema;
- module-specific policy remains in the module that understands it.

Tradeoffs:

- existing Forum/Blog/Product category tables require staged migration/backfill;
- historical Taxonomy ownership guardrails and contract-matrix fixtures must be rewritten with the
  Category implementation;
- Product and Forum have category-specific policy/projection state that must become bindings rather
  than being blindly moved into Taxonomy;
- Flex donor onboarding still has too much per-donor plumbing and should continue to converge on the
  reusable adapter established by `taxonomy.category`.

## Migration constraints

- Preserve existing category UUIDs when possible.
- Do not drop local category translations/hierarchy until Taxonomy backfill and consumer read/write
  cutover are verified.
- Do not register a duplicate `forum/category`, `blog/category` or `product/category` Translation
  provider after Taxonomy is canonical.
- Keep consumer relation/binding tables tenant-safe and module-owned.
- Media remains the binary lifecycle owner; Taxonomy/Flex reference Media identities.
- Topic Flex fields must remain optional extension data and must not replace normalized Forum
  invariants.
- Keep attached Translation resource state/journal owner-owned by Flex; do not add host-side revision
  counters, polling reconstruction, or dual mutation paths.
- Update focused source/runtime guards atomically with each ownership cutover.

## Verification

The completed migration must prove:

- Taxonomy Category route/scope/tenant uniqueness and hierarchy cycle/depth/order semantics;
- exact locale/fallback behavior with `effective_locale` preserved;
- Taxonomy Translation CAS/progress/change-cursor behavior for Category;
- cross-tenant consumer category bindings are rejected;
- `taxonomy.category` Flex definitions/values are tenant-scoped and localized when configured;
- attached Flex ChangeCursor revisions are durable, resource-scoped, transaction-stable and bounded
  by a reader high-water mark;
- schema eligibility/key moves and deletes fan out to the real affected resource ids despite FK
  cascades, while backfill emits no historical journal entries;
- Category hard delete ends with a same-transaction `deleted` tombstone for any existing attached
  Translation resource;
- `forum.topic` remains a registered Flex donor and unsupported entity types still fail closed;
- Topic custom fields cannot overwrite or substitute normalized Forum business fields;
- Forum mounted multilingual/RTL category surfaces consume Taxonomy-owned localized category data.

## Follow-up plan

See `docs/architecture/taxonomy-flex-category-platform-plan.md` for the staged implementation and
consumer migration sequence.
