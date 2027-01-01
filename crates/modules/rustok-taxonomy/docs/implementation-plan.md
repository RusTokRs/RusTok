# Implementation plan for `rustok-taxonomy`

## Selected Category/Flex lifecycle checkpoint (2026-12-25)

Category uses the portable `TaxonomyCategoryRevisionPort<T>` for scoped identity,
revision locking, compare-and-swap advance and bounded inventory; host Flex
GraphQL values and attached Translation owner/progress use the same selected
native Taxonomy participant. Flex's generic storage port owns schema fencing,
shared and localized values, clear and hard-delete/tombstone semantics. Updates
acquire the schema generation fence before the Category lock; deletes clean all
capability data under the owner lock without acquiring a new schema lock. The
owner transaction commits or rolls back values, revisions, cleanup and deletion
as one operation.

The published generic `TaxonomyCategoryDeleteCleanupPort<T,E>` is injected
by host composition into Product's revision-checked leaf deletion and Blog's
module Category deletion; Distribution no longer publishes an unbound default
Product factory. Both host and background Product composition reuse the
selected native instance. Explicit host-provided overrides remain supported;
missing cleanup fails closed. Generic `delete_term` and `delete_module_term_in_tx` refuse Category, including
unprotected global Categories, and leave Tag deletion unchanged.

Evidence: real SQLite/PostgreSQL selected Category contract scenarios passed:
shared/exact locale, unchanged revision, tenant isolation, generic bypass
refusal, corrupt cleanup rollback, clear without deleting the owner, canonical
global delete, Blog module delete, Product leaf delete and final PostgreSQL
Translation tombstone. Server Product/Blog/Taxonomy/Flex profile compiled; Category hierarchy (8/8) and presentation/Media (23/23) regression tests passed. The CAT-4
static guard now checks selected contracts rather than obsolete call spellings.
Selected Tenant locale and general definition/schema authority remain follow-up.

## Current state

`rustok-taxonomy` is the canonical shared classification capability. It owns stable term identity,
localized copy and routes, aliases, scope rules and the shared Category model. Consumer modules keep
their own relations/bindings and domain policy; Taxonomy must not become a generic polymorphic
`owner_type/owner_id` attachment store.

The accepted kind surface is:

- `Tag` — flat shared vocabulary used by Blog, Forum, Product, Profiles and other consumers;
- `Category` — shared hierarchical classification reused across Forum, Blog, Product and future
  modules.

This plan follows `DECISIONS/2026-08-22-taxonomy-category-flex-ownership.md` and
`docs/architecture/taxonomy-flex-category-platform-plan.md`. Those decisions supersede historical
Tag-only/flat-vocabulary text that kept category identity, hierarchy and canonical translations in
consumer modules.

Term identity is locale-independent. Locale normalization and fallback use `rustok-content`.
Localized route keys have one storage namespace per `tenant + kind + scope + locale`, with
`taxonomy_term_route_keys` as the route ownership authority. Taxonomy terms retain hard-delete
semantics rather than a hidden archived lifecycle.

`TaxonomyTranslationTargetProvider` remains the single Translation owner for canonical Taxonomy
copy. Category reuses that provider; Forum, Blog and Product must not retain duplicate category
Translation providers after their cutovers.

## FFA/FBA boundary

- FFA status: `not_started`
- FBA status: `boundary_ready`
- Structural shape: `no_ui_boundary`

`rustok-taxonomy-ports` publishes `TaxonomyTermNamesReadPort` for Product
catalog projections. The embedded provider requires a service or system actor,
the term-name read claim and a deadline. It resolves up to 256 tenant-scoped IDs
per request using the same locale fallback as native Taxonomy reads. Missing
and foreign-tenant terms are omitted. Product retains its native transaction
seam for reading names of terms written in the same transaction. The standalone
term-name service and Product outgoing adapter use authenticated gRPC. The
[Taxonomy FBA registry](../contracts/taxonomy-fba-registry.json) records the
`taxonomy.term_names_read` contract and its conformance tests. The gRPC package
identity is unchanged and separate from this registry ID. The `owner_read` suite passed with
`--features service`. Product hydrated a tag through embedded and loopback gRPC
providers with Product and Taxonomy on separate SQLite databases. The suite
verified locale fallback, missing and foreign IDs, credential and tenant-scope
refusal, deadline and batch bounds, and a retryable transport failure on shutdown.
The standalone Product PostgreSQL fixture passed with the Taxonomy binary
running on a separate database. The two Product storefront list ports returned
the tag and reported retryable unavailability after Taxonomy stopped. The
Taxonomy binary also rejected an unmigrated PostgreSQL database at startup.

On 2026-12-19, `cargo test --locked --offline -p rustok-taxonomy --test owner_read`
passed all 6 native tests. An empty batch now validates both locales before
returning an empty result without a storage lookup. The focused run covers
the embedded Product catalog through the published read port; it does not
rerun gRPC, PostgreSQL, or server factory-selection tests.

The published `TaxonomyAttachedTagNamesReadPort` extends the existing owner
read shape for consumers with distinct requested, preferred and tenant locale
chains. It carries only tenant-scoped Tag snapshots, preserves the canonical
name fallback and uses the existing trusted read claim and 256-ID bound. Its
SQLite owner case and all six earlier native owner-read cases passed on 2026-12-22 (7/7), including co-located tag reuse, caller
rollback, foreign-tenant absence and caller/batch refusal. The FBA layout and
portable dependency tree pass without ORM or owner runtime. Native tag writes
remain in `EmbeddedTaxonomyOwnerPort`, never the portable package. The
selected Distribution adapter and server round-trip passed on SQLite; alias
coalescing, tag order and profile locale fallback are exercised through
Profiles. No independently deployed write is claimed.

Taxonomy uses the shared locale selection in `rustok-api::locale`. The
`mod-taxonomy` host and distribution features select Taxonomy independently of
Content. The mounted translation provider uses the host-selected Events
publisher for global Tag reindex events. Taxonomy still uses
`rustok-outbox-storage` for translation operation receipts. The Outbox module
supplies those storage migrations.
The `rustok-distribution` library test
`selected_taxonomy_composes_without_content` passed with only `mod-taxonomy`
enabled. It verified the composition with Taxonomy and Outbox registered.
Distribution composes the native Product and Groups adapters from each
consumer's local contract and Taxonomy's `EmbeddedTaxonomyOwnerPort`. Taxonomy
owns term-name resolution, tag creation, category projections and presentation
preparation; Distribution no longer constructs the concrete Taxonomy service.
Product keeps strict hierarchy projection and Groups retains its existing
projection rules. Category writes use the Taxonomy-owned hierarchy → term →
revision lock sequence. Name reads after a write, category CAS and mutation
continue on the caller's transaction. Neither this port nor a selected native
factory implies equivalent remote support.

Explicit Product and Groups factories remain selected over the embedded
baseline; the server's Product catalog composition uses the registered factory
as well. Existing rollback, locale and scoped-category integration tests
continue to exercise these calls. The new server factory-precedence regression
is source coverage; execution remains pending.
[Native Taxonomy composition](../../../../DECISIONS/2026-11-25-taxonomy-native-composition.md)

Distribution's focused SQLite tests passed for the Product same-ID category
write and route and presentation preservation. The Groups composition test
passed with `mod-groups,mod-taxonomy`. It verified selected-provider resolution,
foreign-tenant refusal, unavailable propagation, and command receipt replay.

On 2026-12-19, the Distribution Product binding passed all 8 tests in a
clean SQLite build:

```bash
cargo test --locked --offline -p rustok-distribution --no-default-features --features mod-product --test product_taxonomy
```

The Product adapter reused the same tag ID across committed requests and
resolved its name through the locale fallback. A SQLite trigger refused
the Product link insert only after the new Taxonomy term was visible in
the same transaction. The real Product update returned the refusal, and
its prior revision and link survived without an orphan term. Tests for
the server factory, PostgreSQL and Groups have separate evidence.

## Category ownership contract

Taxonomy-owned Category data includes:

- stable UUID and `canonical_key`;
- tenant and `global | module` scope;
- localized `name`, `slug`, `description` and aliases;
- parent/child hierarchy and sibling ordering;
- cycle, maximum-depth and same-scope invariants;
- canonical presentation: bounded semantic icon key, canonical color and typed Media identities;
- revision/change evidence used by Translation/cache consumers;
- opt-in Flex extension capability for tenant-defined fields.

A Category without an explicit hierarchy placement is a root category with default position `0`.
Hierarchy is typed Category storage, not a generic term relation: Tags do not acquire parent/child
semantics merely because they share the Taxonomy term table.

Canonical Category presentation is also separate typed storage. An absent presentation reads as an
empty canonical presentation at revision `0`. Presentation has its own optimistic revision because a
color/icon/image change must not invalidate the Taxonomy term revision used by Translation CAS.
Media remains the binary lifecycle owner: Taxonomy stores only typed Media identities and runtime
composition must validate same-tenant active public images before a write. Delivery URLs, storage
paths and blob lifecycle are never copied into Taxonomy.

Consumer-owned state stays outside Taxonomy. Examples include Forum moderation/audience/posting
policy and counters, Product merchandising/navigation assignment semantics, Blog placement policy,
and every module's typed relation/binding between its domain objects and a Taxonomy category.

## Flex boundary

`flex` is the platform custom-fields capability. Taxonomy must not build a second custom-fields
engine.

After canonical Category presentation is stable, `taxonomy.category` becomes an explicit Flex donor.
Built-in Category identity, hierarchy, localization, routes and canonical presentation remain
normalized Taxonomy fields. Flex supplies administrator-defined extension fields, validation,
localized values, transport and generic admin schema-builder behavior.

Forum Topic remains an intentional Flex donor for optional tenant-defined topic fields. That does not
move Forum business invariants such as route identity, moderation state, category binding, accepted
solution, counters or access policy into Flex.

## Current implementation sequence

### TAXONOMY-CAT-1 — ownership decision and guardrails — COMPLETE

PR #3680 accepted Taxonomy as the canonical shared Category owner and Flex as the only runtime
custom-fields capability. The Taxonomy ownership/kind guardrails allow the intentional Category kind
and typed shared hierarchy while still rejecting generic polymorphic consumer storage.

### TAXONOMY-CAT-2 — Category kind + hierarchy foundation — COMPLETE

PR #3681 added `TaxonomyTermKind::Category`, Taxonomy-owned hierarchy persistence, bounded placement
APIs and storage-level hierarchy enforcement. Category writers are tenant/scope bounded, Tags are
rejected, position is non-negative, depth is capped at 16, and cycle prevention is enforced in both
service and storage boundaries. PostgreSQL hierarchy mutations serialize per tenant so concurrent
opposite moves cannot both commit an invalid cycle.

Retained focused evidence:

- `Taxonomy Ownership Boundary` and `Taxonomy Lookup Contract` passed on the final PR head;
- exact-head `Taxonomy PostgreSQL Evidence` run `32571095910` passed source contract, canonical
  PostgreSQL 16 migrations, Category hierarchy contention, route-registry contention evidence,
  Translation-target CAS/change-cursor evidence and the final gate;
- PR #3681 was squash-merged as `8746be7d5adcee0fd33005cb90065b92e3ba2cda`.

### TAXONOMY-CAT-3 — canonical Category presentation — COMPLETE

PR #3682 added `taxonomy_category_presentations` as canonical Taxonomy-owned storage with:

- `icon_key` — normalized bounded ASCII kebab-case design token, maximum 64 bytes;
- `color` — normalized lower-case `#rrggbb` or `#rrggbbaa`, accepting short/long hex input only;
- `image_media_id` and `cover_media_id` — typed Media identities, never copied delivery URLs;
- independent presentation `revision` with full-replacement compare-and-swap semantics;
- empty revision `0` when no canonical presentation row exists;
- normalized no-op writes that do not advance presentation revision;
- Category-only read/write APIs; Tags cannot acquire Category presentation;
- an owner-neutral `TaxonomyCategoryMediaReferenceValidator` boundary. Runtime composition must
  delegate validation to the Media public-image owner contract and reject cross-tenant or non-public
  assets. Taxonomy does not add a hard compile/runtime dependency on Media merely to store optional
  identities.

The presentation revision is deliberately distinct from `taxonomy_terms.revision`. Translation
resource/source/target CAS remains about localized text; a presentation change must not invalidate a
text proposal. Consumer-specific presentation overrides remain future binding policy and must layer
over canonical Taxonomy values rather than copying them when a binding is created.

Retained focused evidence:

- final head `c397dda2bc04a32974077dd2dbfd418797b56e1a` passed `Taxonomy Ownership Boundary` and
  `Taxonomy Lookup Contract`;
- exact-head `Taxonomy PostgreSQL Evidence` run `32572959402` passed the canonical PostgreSQL 16
  migration graph plus direct Category presentation storage guard/same-revision CAS evidence;
- PR #3682 was squash-merged as `7bb105d10fc99cb5271d008d3cb62395dee5cacf`.

### TAXONOMY-CAT-4 — Flex Category donor — COMPLETE

PR #3683 delivered the reusable backend donor foundation. It intentionally extends Flex rather than
adding a Taxonomy-specific custom-fields engine:

- `taxonomy.category` is a namespaced Flex entity type;
- Flex owns generic attached field-definition persistence keyed by tenant and donor entity type;
- Flex owns optional generic shared attached values while reusing the existing localized-value store;
- the server field-definition registry registers `taxonomy.category` when Taxonomy is compiled;
- the server value adapter validates the real owner identity as the same-tenant
  `TaxonomyTermKind::Category` before reading or writing generic Flex rows;
- shared and localized prepared writes/deletes are committed atomically through a host transaction;
- generic definitions reuse the existing validation, event and durable cache-generation contracts;
- exact-locale authoring remains separate from read fallback, so editing one locale cannot seed
  another locale with fallback text.

PR #3684 completed the real Category instance boundary through the existing generic Flex surface:

- Flex owns the attached-value GraphQL read/update/delete port and transport types;
- tenant identity and tenant-default locale come from trusted GraphQL context rather than caller
  payload;
- the server adapter rejects Tags, foreign-tenant Categories and stale UUIDs before any attached Flex
  value read/write;
- shared and localized Category values resolve through the existing generic Flex schema/validation
  path, including requested-locale to tenant-default fallback;
- Taxonomy hard-delete invokes an injected cleanup port inside the owner transaction, while Flex alone
  deletes its generic shared/localized value rows;
- Taxonomy still owns no duplicate field-definition service, validator, localized-value engine or
  custom form/schema-builder implementation.

Retained focused evidence:

- PR #3683 final head `532444698ee3d1451603bd734ef3ef308c718044` passed `Taxonomy Category Flex Donor Contract`
  run `32587184715` and `Taxonomy PostgreSQL Evidence` run `32587184591`, then squash-merged as
  `5f063e5fcc56fa1af7859ede19aa3b345f05d218`;
- PR #3684 exact head `1c9e79a790cac08005b82a73aa44c98a5194f5c0` passed `Taxonomy Category Flex Donor Contract`
  run `32597360518`: source boundary, scoped Rust 1.96 formatting, generic definition/value contracts,
  bounded Taxonomy owner identity, server host compile, generic PostgreSQL donor roundtrip and the
  real Category PostgreSQL transport/hard-delete E2E all succeeded;
- the same #3684 head passed `Taxonomy Ownership Boundary` run `32597360409` and complete
  `Taxonomy PostgreSQL Evidence` run `32597360469`, including canonical PostgreSQL 16 migrations,
  Category presentation CAS, hierarchy contention, route-registry contention, Translation-target
  evidence and the final gate;
- PR #3684 was squash-merged as `4ea8a0362ef9210294750c4c9766787a7191914f`.

**Done:** a tenant can add, edit, localize, resolve and remove custom fields on real Categories through
the platform Flex transport/schema-builder boundary, with tenant/kind ownership and hard-delete
cleanup proved, while Taxonomy implements no second field-definition service, validator or custom
form engine.

### TAXONOMY-CAT-5 — Forum category cutover — COMPLETE

Forum is the first consumer migration because FORUM-25 exposed the ownership conflict.

Migration rules:

- preserve existing Forum category UUIDs as Taxonomy term UUIDs where possible;
- backfill canonical localized copy, routes, hierarchy and presentation into Taxonomy;
- replace Forum category identity with a typed Taxonomy Category binding/reference;
- keep only Forum-specific policy, counters and demonstrated presentation overrides in Forum;
- remove `forum_category_translations` and `ForumCategoryTranslationTargetProvider` only after
  deterministic backfill/read-write cutover evidence;
- make Forum admin/storefront consume Taxonomy `requested_locale`/`effective_locale` projections;
- keep Topic Flex support independent of Category migration;
- retain mounted multilingual/RTL browser parity only against Taxonomy-owned Category data and execute it in the final production-validation phase.

**Backend cutover status: COMPLETE.** Forum Category canonical identity, localized copy, routes,
aliases, hierarchy, sibling ordering and presentation are Taxonomy-owned. Forum retains typed
membership/binding plus Forum-specific policy, counters, moderation, subscriptions and lifecycle.
The duplicate Forum Category Translation provider is retired, canonical reads/writes/search no longer
consume the donor tables, and migration `m20260824_000031_retire_forum_category_legacy_storage`
removes the old translation/route-alias/change-cursor tables only after a fail-closed same-ID
Taxonomy ownership preflight.

Accepted CAT-5 slices already in `main`:

- PR #3686 added the tenant-safe one-to-one Forum → Taxonomy Category binding seam; PR #3688 added
  deterministic same-UUID backfill of localized copy, routes/aliases, hierarchy and presentation;
  PR #3689 exposed the bounded Taxonomy Category owner projection; PR #3690 added transactional
  Taxonomy Category owner-sync.
- PR #3691 moved Forum Category commands to transactional Taxonomy dual-write. PR #3693 moved public
  Category get/list reads to the Taxonomy projection. PR #3695 exposed the module route-match
  projection used by the Forum route cutover. PR #3696 moved Category tree reads and public mutation
  responses to Taxonomy-backed projections.
- PR #3697 moved Category route reads to the Taxonomy route registry. PR #3698 made Taxonomy the
  authoritative route-write/collision owner. PR #3699 moved append-only Category alias history into
  Taxonomy so Forum stopped reading/writing `forum_category_route_aliases` at runtime.
- PR #3700 removed `forum_category_translations` as a command-copy/placement donor: create/update use
  command input plus exact Taxonomy copy, while move/reorder synchronize structure over Taxonomy-owned
  copy. PR #3701 retired `ForumCategoryTranslationTargetProvider`, Forum Category Translation
  progress/change-cursor ownership and switched operator locale enumeration to Taxonomy.
- PR #3702 moved Search Category locale/candidate enumeration to typed bindings plus Taxonomy
  `available_locales`. PR #3703 moved public Category cursor-page materialization, ordering,
  hierarchy and presentation to a Taxonomy-backed read-model owner wrapper.
- PR #3704 stopped canonical create/update/import writes to the legacy Forum translation mirror.
  PR #3705 removed more than one thousand lines of dead private Category CRUD/locale/tree runtime and
  left the old Category persistence module only with transaction helpers still needed by Forum-owned
  policy/counter/import workflows.
- PR #3706 added irreversible legacy-storage retirement after the deterministic backfill. The
  migration requires every current Forum Category to have a same-ID, same-tenant Taxonomy Category in
  `module/forum` scope, removes obsolete cross-table route guards, then drops
  `forum_category_route_aliases`, `forum_category_translations` and `forum_translation_changes`.
- PR #3708 added the retained mounted multilingual/RTL Playwright evidence source, dedicated config,
  machine-readable execution contract and source verifier. Its contract remains
  `source_ready_maintainer_execution_pending`: it does not claim browser execution, deployment
  provenance or final production-validation completion. CAT-5 implementation completion is tracked
  separately from that mounted evidence.
- PR #3750 added the credential-safe `Forum Category Taxonomy Browser Evidence` execution handoff.
  Pull requests run the source verifier and Playwright compile-list without mounted credentials; the
  mounted browser job is `workflow_dispatch`-only and reads authenticated storage state plus fixture
  inputs from a maintainer-selected GitHub environment. Its merge deliberately did not claim browser
  execution, deployment provenance or final production-validation completion.
- PR #3752 made the mounted Forum Category admin evidence locale-addressable through the exact
  normalized `categories/<locale>` module subpath while preserving legacy `/categories` behavior,
  so fresh authenticated browser navigation can deterministically select RTL and fallback locales.
- PR #3753 strengthened the retained browser packet so authenticated admin and storefront root/child
  localized headings must resolve to browser-computed `direction: rtl`, not merely retain source
  `dir="auto"`.
- PR #3755 aligned the machine-readable CAT-5 execution claims with the computed RTL runner contract
  and made the focused verifier reject regressions to weaker admin/storefront RTL claims.
- PR #3757 made the mounted `workflow_dispatch` fail closed outside `refs/heads/main`, so stale-branch
  browser evidence cannot be mistaken for completion evidence.
- PR #3758 scoped the raw authenticated admin storage-state JSON to the single materialization step;
  PR #3759 delayed credential-file creation until after source verification, dependency install and
  Chromium setup, passed only the step-output path to Playwright and retained unconditional cleanup.
- PR #3760 preflighted all mounted targets as credential-free HTTP(S) URLs without fragments before
  authenticated storage-state materialization while retaining runner-side URL validation.
- PR #3761 closed the focused pull-request path set over every runtime/source seam guarded by the
  retained verifier plus the next-admin package manifests.
- PR #3762 moved bounded non-empty/control-character validation for every non-secret mounted fixture
  value before authenticated-state materialization; PR #3763 moved the static locale→URL, fallback
  requested/effective and storefront alias/canonical relationship checks to that same pre-auth
  boundary. The execution contract remains `source_ready_maintainer_execution_pending`.
- PR #3771 confined the historical `forum_category_translation` entity to crate-private migration
  compatibility and removed the retired runtime Category→translation SeaORM relation without
  rewriting the published deterministic backfill migration.
- PR #3772 removed the unreachable private pre-cutover Category read-model donor path, including its
  legacy translation query and Category cursors, while preserving the Topic/Reply delegate and adding
  an executable exact-SHA ownership/compile/regression gate.
- PR #3774 isolated the live Category mutation support used by import/projection-owner composition
  from the narrow `CategoryService` persistence seam without changing mutation behavior, and closed
  the focused binding verifier/path/formatting boundary over those support sources.
- PR #3775 made the transactional Category metadata-update owner fail closed on placement changes,
  removing the dormant direct `active.position` write so future internal callers cannot bypass the
  atomic move/reorder commands and their Taxonomy hierarchy synchronization.

Retained focused evidence for the foundation:

- PR #3686 exact head `7e64eb9d3fc3af4d8e7b7ec1063cf45ea8859c58` passed `Forum Taxonomy Category Binding Contract`
  run `32659255474` and `Migration Compatibility` run `32659255365`, then squash-merged as
  `9af3a113c28ecb964dd9ff1737a7ddd69e916f23`;
- PR #3688 exact head `70f2ca9778fa4bd472e6b7f2e2c980013ba2dbef` passed
  `Forum Taxonomy Category Backfill Contract` run `32665020688` and `Migration Compatibility` run
  `32665020664`, then squash-merged as `feeaa0b5a16ea2898fb7b7d222e7b30d55605870`;
- PR #3689 exact head `4ee5fa31bd9f96bada3cb6aea6c3dd8ef846fc53` passed `Taxonomy Lookup Contract` run
  `32668871962`, `Taxonomy Ownership Boundary` run `32668871968` and `Taxonomy PostgreSQL Evidence`
  run `32668871894`, then squash-merged as `5f9c875ab91ec536a08a6b6ec60de7bf315da6f6`;
- PR #3690 exact head `3c33324b2d6389295eb4fe6f0d0a035ad1905f67` passed
  `Taxonomy Category Owner Sync Contract` run `32683541704`, `Taxonomy Ownership Boundary` run
  `32683541614`, `Taxonomy Lookup Contract` run `32683541624` and `Taxonomy PostgreSQL Evidence` run
  `32683541607`, then squash-merged as `0b09edd2a07f19cd0e8cf4820681a3ed73d09c09`;
- PR #3750 exact head `6cf7325a4f32a1cff6859792978523e21913e873` passed `Forum Category Taxonomy Browser Evidence`
  run `33306801105`: exact checkout, source contract and retained Playwright compile-list succeeded,
  while the mounted multilingual/RTL job was correctly skipped on the pull-request event. PR #3750
  was squash-merged as `287db4a8857663e0355712d9cb5893f118f65608`;
- PR #3752 exact head `448e50a2b499aedeea45c5d448b0f832a51f9da0` passed focused
  `Forum Category Taxonomy Browser Evidence` run `33365642047` and was squash-merged as
  `2f5e03e8cb5c0577686e0cf527f93d8897b46fbe`;
- PR #3753 exact head `cfe009e9cfa10d0c78c7768489467669577003e0` passed focused
  `Forum Category Taxonomy Browser Evidence` run `33387441260` and was squash-merged as
  `4471ef63d0f49f683b819b527baaf13d45ec8297`;
- PR #3755 exact head `c33b632710401a34caedab96fb384aff88d99c78` passed focused
  `Forum Category Taxonomy Browser Evidence` run `33389998207`: exact checkout, source contract,
  dependency install and retained Playwright compile-list succeeded while the mounted job was
  correctly skipped on the pull-request event. PR #3755 was squash-merged as
  `f4de7c3ccbc1c0b32c9c6bcd6f0394e07981a063`;
- PR #3757 exact head `4dd055b54e5d15f7329acff802688a74e52d3a7e` passed focused run
  `33393245584` and was squash-merged as `246aadc49857bfd8442bb526d0da7713061d0b60`;
- PR #3758 exact head `362fd08972875cd20f0ff45487d56cd82daa77f5` passed focused run
  `33395511932` and was squash-merged as `b04434a1172db0282eaf4afe45e603ba6f75edb2`;
- PR #3759 exact head `5644a2ffd6c4836bb6d7a36178f65af87a8f0099` passed focused run
  `33395884361` and was squash-merged as `befdc7f6ddcd506a24f5d069dbb4ad17a14556fb`;
- PR #3760 exact head `8f29938750c71cc41711eb5a8b39022fc64faa68` passed focused run
  `33398827860` and was squash-merged as `14ffe3729870a929c2621ed68483ddaf10a3dfee`;
- PR #3761 exact head `aff03fdf06df6529cc9176dff02a524d07b035ff` passed focused run
  `33403955051` and was squash-merged as `2e2774e67bae5c7c8aef3db56f3d402771137d48`;
- PR #3762 exact head `067f6ec3c2c138a29265a172ae17632c9269827b` passed focused run
  `33404692954` and was squash-merged as `a64f2b1c36112f6e8e4cd9166040bfcfaf11e877`;
- PR #3763 exact head `5bd030a05e5ca59dcd6b6c317cf22400fc20b1f9` passed focused run
  `33405293672` and was squash-merged as `261ce7e00629b0759042d3ebca62e6c9e2f39216`;
- PR #3771 exact head `13919479c99ec755d1f7cc3f758c14680d821659` passed focused
  `Forum Taxonomy Category Backfill Contract` run `33436045515`, including the updated source boundary
  and full `cargo check --locked -p rustok-forum --lib`, then squash-merged as
  `2f1f97a65c4719ae4f793ff81b925fe0e6121936`;
- PR #3772 exact head `4cf6e711d6b56dbd9cf9222bbfd4c3f04d1a0391` passed focused
  `Forum Read Model Category Taxonomy Copy` run `33437621508`: exact-SHA ownership verification,
  Rust formatting, full Forum library compile and retained Topic unread SQLite regression all
  succeeded; Browser E2E, Hardening Gates and Ecommerce Hardening also passed on that head. PR #3772
  was squash-merged as `3b15ab139636d31dca027045d3a53a5769a62b1a`;
- PR #3774 exact head `6815c17cffbac3f10db3f94a7058aba78201bef8` passed focused
  `Forum Taxonomy Category Binding Contract` run `33468821321`: exact-SHA source verification,
  focused Rust formatting, the runtime binding contract and full Forum library compilation all
  succeeded; Browser E2E, Hardening Gates and Ecommerce Hardening also passed. PR #3774 was
  squash-merged as `7ec72d3d890e3ead9d8618db179fa55bf50477e7`;
- PR #3775 exact head `1d4db5dd40f0183f36c4802261b8193d377a3db8` passed focused
  `Forum Taxonomy Category Binding Contract` run `33470821294`: exact-SHA source verification,
  focused Rust formatting, the runtime binding contract and full Forum library compilation all
  succeeded; Browser E2E run `33470821176`, Hardening Gates run `33470821175` and Ecommerce
  Hardening run `33470821177` also passed. PR #3775 was squash-merged as
  `95a25063b613105ce78eac13b3b025aaa3e17380`.

The retained browser execution packet itself remains hardened through PR #3763. The CAT-5 backend
handoff is actualized through PR #3775: PR #3771/#3772 removed the remaining runtime legacy
translation/read donors, PR #3774 isolated the still-live shared Category mutation support from the
narrow persistence seam, and PR #3775 fail-closed transactional metadata updates against placement
bypasses. The mounted execution path is main-only; the raw authenticated state is step-scoped and
materialized late into a restricted `RUNNER_TEMP` file whose path is exposed only to Playwright; all
non-secret fixture values, URL safety and static locale/fallback/alias relationships are checked
before that credential exists; and focused pull-request triggers cover every verifier-owned source
seam. The retained mounted execution packet remains required for the final production-validation
phase, but it no longer gates CAT-5 implementation completion.

**Implementation status: COMPLETE.** The backend ownership/storage cutover above is complete and the
retained source/browser contracts guard the Taxonomy-owned behavior. No backend donor/storage cutover
remains. The still-unexecuted mounted multilingual/RTL browser packet is deferred to the final
production-validation phase below; it must not reopen CAT-5 implementation scope unless it exposes a
real source/backend regression.

### Blog consumer cutover — COMPLETE

The Blog Category source/storage cutover is complete through TAXONOMY-CAT-12. Canonical localized
copy, route history, hierarchy projection and Translation ownership are Taxonomy-owned through the
same-ID Blog-to-Taxonomy binding; Blog retains only its typed binding plus module-specific
membership/settings/revision state. The former `blog/category` provider, Blog Category change
journal and Blog-local donor translation storage are retired. The owner-scoped Blog documentation
cursor is actualized through TAXONOMY-CAT-17.

### TAXONOMY-CAT-6 — Product and later consumers — IN PROGRESS

The PostgreSQL Product Category canonical/hierarchy donor cutover is source-complete through
TAXONOMY-CAT-34. CAT-6 remains open for explicitly accepted later-consumer work and for any future
backend-bounded Product compatibility retirement; it does not imply that retained Product domain
state should move into Taxonomy.

Accepted Product slices already in `main`:

- PR #3735 / TAXONOMY-CAT-23 added the PostgreSQL tenant-safe one-to-one
  `product_catalog_category_taxonomy_bindings` seam without runtime cutover;
- PR #3736 / TAXONOMY-CAT-24 added deterministic same-ID Product Category backfill into Taxonomy,
  including localized canonical copy, route ownership, hierarchy and binding-last fail-closed checks;
- PR #3737 / TAXONOMY-CAT-25 closed the post-backfill creation gap by synchronizing every new Product
  Category locale/hierarchy into Taxonomy inside the existing Product transaction before binding,
  event and commit;
- PR #3738 / TAXONOMY-CAT-26 moved the PostgreSQL Product Category list canonical `name`, localized
  `slug` and `parent_id` reads to `TaxonomyOwnerCategoryReader`, while Product retains `code`, `kind`,
  `path` and path ordering. Missing/mismatched binding or owner state fails closed;
- PR #3739 / TAXONOMY-CAT-27 isolated Product-only localized `meta_title` / `meta_description` into
  PostgreSQL `catalog_category_seo_translations`, deterministically backfilled legacy SEO, and kept
  new SEO writes in the same Product transaction before Taxonomy owner-sync;
- PR #3740 / TAXONOMY-CAT-28 stopped new PostgreSQL Product Category creates from writing
  `catalog_category_translations`, while retaining non-PostgreSQL donor reads/writes and keeping
  Product SEO plus Taxonomy owner-sync atomic;
- TAXONOMY-CAT-29 physically retired PostgreSQL `catalog_category_translations` only after same-ID,
  same-tenant Taxonomy identity/locale coverage and exact Product-owned SEO parity proved the donor
  safe to drop. Non-PostgreSQL backends keep the legacy donor read/write compatibility path;
- TAXONOMY-CAT-30 moved PostgreSQL effective-form/schema inheritance and inherited attribute-group
  label ancestry to the Taxonomy Category hierarchy while retaining Product schema/attribute policy;
- TAXONOMY-CAT-31 moved the PostgreSQL schema-directory result order to Taxonomy parent/position
  ordering while retaining Product `path` as a navigation projection;
- TAXONOMY-CAT-32 stopped new PostgreSQL Product Category creates from materializing closure rows;
- TAXONOMY-CAT-33 retired the historical PostgreSQL closure-parity commit invariant while preserving
  Product parent-cycle rejection and truthful one-step rollback reconstruction;
- PR #3746 / TAXONOMY-CAT-34 physically retired PostgreSQL `catalog_category_closure` after the
  hierarchy-consumer, write and invariant cutovers. The focused storage/write/invariant gates and
  Migration Compatibility fresh/N-1 matrix passed on exact head before squash merge as
  `698684e94fbbe273b6b29209aee221d77525bcbc`.

**Current Product cursor: TAXONOMY-CAT-34.** On PostgreSQL, Taxonomy is the canonical Category
identity/localized-copy/route/hierarchy/order owner. Product no longer retains a canonical Category
translation donor or closure storage authority on that backend.

Product continues to own `code`, `kind`, virtual rule state, activation/soft-delete lifecycle,
Product-specific metadata, localized SEO, schema/attribute definitions and assignments,
product/category membership, merchandising semantics and the `parent_id` / `path` / `level`
projections retained for Product navigation/lifecycle contracts. CAT-30/31 changed the canonical
PostgreSQL hierarchy/order source; they did not transfer those Product business contracts into
Taxonomy.

Non-PostgreSQL backends intentionally retain `catalog_category_translations` donor reads/writes and
`catalog_category_closure` hierarchy compatibility until an equivalent tenant-safe Taxonomy cutover
is separately designed and verified.

**Next:** no TAXONOMY-CAT-35 Product slice is currently defined or accepted. Do not infer a new donor
retirement merely from the CAT-34 number. Any next Product slice must start from fresh `main`, name an
explicit backend and ownership boundary, and preserve the Product-owned contracts above. Later
Category consumers continue one at a time under the same typed-binding/backfill/read-write-cutover
evidence rules.

**Product PostgreSQL done when:** the CAT-34 state remains green under focused and migration
compatibility evidence, with Taxonomy canonical ownership and Product policy/navigation ownership
both preserved. CAT-6 as a whole remains open only for separately accepted later-consumer or
backend-compatibility work.

## Lookup and Translation invariants

The existing route and Translation machinery remains authoritative for both demonstrated kinds:

- `taxonomy_term_route_keys` serializes localized slug/alias ownership;
- module scope is preferred before global scope where module lookup semantics apply;
- requested locale -> explicit fallback -> platform fallback remains the presentation order;
- `requested_locale` and `effective_locale` must both survive owner projections;
- localized authoring never copies fallback content into the target locale;
- hard deletion releases canonical/route identities through owner-controlled persistence semantics;
- Translation applies use resource/source/target revision CAS and durable owner change cursors.

A richer bounded resolver must preserve each resolved term's `effective_locale`; consumers must not
label fallback text with the requested/content locale when Taxonomy resolved another locale.

Exactly one stale-revision candidate may commit for a same-snapshot Translation apply; competing
stale candidates close as conflicts without advancing durable revision/change evidence twice.

### CAT-4 attached Flex fixture boundary

The CAT-4 source guard follows the transaction-bound Category deletion helper:
Taxonomy locks and records owner evidence, invokes host Flex cleanup with the same
transaction, deletes the exact tenant/category/revision row, and the owning
transaction commits. The host cleanup also writes the Flex deletion evidence.
Serving GraphQL resolves lifecycle-governed write admission; the detached adapter
is reserved for isolated persistence/port tests.

The manual `taxonomy_category_flex_attached_postgres` host case now acquires a
fresh exclusive database using `RUSTOK_FLEX_TEST_POSTGRES_URL` with disposable
database-creation rights and applies the selected server `Migrator` rather
than constructing missing legacy tables by hand. Both tenant identities are
seeded inside that fixture. The existing detached-port localization, wrong-kind,
cross-tenant denial and hard-delete cleanup assertions remain. Source guard and
fixture changes do not certify a new full host runtime result; that owner test
remains in the manual/scheduled PostgreSQL contract.

## PostgreSQL evidence policy

`Taxonomy PostgreSQL Evidence` is the production-like runtime gate for the canonical migration graph,
Category presentation storage guards/CAS, Category hierarchy concurrency, route-registry contention
and Translation CAS/cursor behavior.

Checked-in evidence snapshots are retained provenance, but runtime-input changes intentionally make
them stale. Staleness requires a fresh successful PostgreSQL run for the intended revision,
manually dispatched or from the scheduled weekly snapshot; it must not prevent the runtime job
from starting. The compatibility source wrapper may bridge only known superseded historical plan
assertions and stale runtime fingerprints while validating the current Category plan markers. Any
structural verifier failure remains fatal. The full workflow gate runs only on schedule or manual dispatch and remains closed unless the
current-head PostgreSQL runtime job succeeds. Automatic push/PR source checks do not run the
runtime job or full gate and do not certify PostgreSQL evidence.

The runtime job must continue to:

- check out and verify the exact scheduled/manual run SHA;
- assert Rust `1.100.1`;
- apply the canonical server Migrator to PostgreSQL 16;
- execute Category presentation storage-guard and same-revision CAS evidence;
- execute Category hierarchy contention evidence;
- execute route-registry contention evidence;
- execute Translation-target CAS/change-cursor evidence;
- archive exact-head metadata and logs.

### Translation target evidence and fixture ownership

The `translation_target_postgres.rs` target uses
`RUSTOK_TAXONOMY_TEST_DATABASE_URL`. Its canonical CAS and resume/delete tests
require the server-migrated schema. A distinct late-commit journal regression
acquires a fresh disposable database with the shared supervised fixture,
applies the Outbox schema and Taxonomy owner's `TaxonomyMigrationSource`,
and registers an independent second pool. It checks that the fast commit is
visible at position 1 before committing the already-inserted slow writer,
then resumes from the first cursor and sees the slow commit at position 2.
The source verifier enforces the current tenant-position journal contract
and schema-only migration source without rewriting historical fingerprints.
The full scheduled/manual owner evidence still requires the canonical server
migration workflow; the focused isolated case is not a substitute.

### Recorded route-registry contention evidence

The route-registry contention test target is
`crates/modules/rustok-taxonomy/tests/route_registry_contention_postgres.rs`. The test proves
two-writer route-key contention under real PostgreSQL 16 lock semantics: two independent writer
connections both complete the route preflight before one is released, contention is forced after
the translation row pre-lock, and the route registry primary key is the storage authority that
ensures exactly one writer commits. The losing writer reports concurrent route claim; its
translation update rolls back. The winner's translation and route reservation commit together, and
exactly one durable route owner remains. This is the translation apply CAS boundary for route key
ownership.

Recorded runtime evidence:

- Final exact-head pull-request run `33407161450` (HEAD `3c42235867036511eabeb87ed421d9d74b7ff997`):
  source contract, canonical PostgreSQL 16 migrations, Category presentation CAS, Category hierarchy
  contention, route-registry contention, Translation-target CAS/change-cursor evidence, artifact
  upload and the final gate all succeeded. Artifact `9763777630`, named
  `taxonomy-postgres-evidence-33407161450-3c42235867036511eabeb87ed421d9d74b7ff997`, has digest
  `sha256:70d124fba72cf14c00f88330639ff8e70200a6f3919963ae0af5cf9760874854`.
- Post-merge main run `33420044854` (HEAD `0ebb3f53aaa2b9ef62be7fea56cb462dcebbdcf6`):
  source contract, canonical PostgreSQL 16 migrations, Category presentation CAS, Category hierarchy
  contention, route-registry contention, Translation-target CAS/change-cursor evidence, artifact
  upload and the final gate all succeeded. Artifact `9768688596`, named
  `taxonomy-postgres-evidence-33420044854-0ebb3f53aaa2b9ef62be7fea56cb462dcebbdcf6`, has digest
  `sha256:bed3651b428a2e779cec8faca0bef804b079655608982ddb3de922549f195303`.
- The historical record “Result 4 is complete for the current runtime input fingerprints.”
  describes that recorded post-merge snapshot only. The current workflow/input fingerprints
  need fresh successful evidence; the schedule conversion is not runtime proof.

The evidence runtime input fingerprints record the exact git object SHAs validated by the successful
post-merge main run. Later changes to any fingerprinted runtime input require fresh PostgreSQL
evidence; changes outside that runtime-input set do not silently invalidate the retained proof.

## Verification

Focused commands for the Category program:

- `cargo xtask module validate taxonomy`
- `node scripts/verify/verify-taxonomy-ownership-boundary-self-test.mjs`
- `node scripts/verify/verify-taxonomy-ownership-boundary.mjs`
- `node scripts/verify/verify-taxonomy-contract-matrix.test.mjs`
- `node scripts/verify/verify-taxonomy-contract-matrix.mjs`
- `node scripts/verify/verify-taxonomy-category-flex-donor.mjs`
- `cargo test --locked -p rustok-taxonomy --test category_hierarchy --test category_presentation --test localized_route_lookup --test route_key_registry -- --nocapture`
- `cargo test --locked -p rustok-taxonomy --test owner_identity -- --nocapture`
- `cargo test --locked -p flex --test generic_attached_definitions --test generic_attached_storage -- --nocapture`
- `cargo test --locked -p rustok-taxonomy --test category_presentation_postgres -- --nocapture` with `RUSTOK_TAXONOMY_TEST_DATABASE_URL` set to PostgreSQL;
- `cargo test --locked -p flex --test postgres_generic_attached_storage -- --ignored --nocapture` with `RUSTOK_FLEX_TEST_POSTGRES_URL` set to PostgreSQL;
- `cargo test --locked -p rustok-taxonomy --lib`
- PostgreSQL commands retained in `.github/workflows/taxonomy-postgres-evidence.yml` and
  `.github/workflows/taxonomy-category-flex-donor-contract.yml`.

Consumer cutovers add their own focused owner, migration, transport, multilingual/RTL and browser
evidence. Unrelated/common workspace CI failures are not a reason to expand a Category PR's scope.

## Change rules

1. Taxonomy owns shared Category identity, hierarchy, localized copy, aliases/routes and canonical
   presentation.
2. Consumer modules own typed bindings/relations and domain-specific policy/state.
3. Do not add generic polymorphic `owner_type/owner_id` consumer persistence to Taxonomy.
4. Do not create duplicate Forum/Blog/Product category Translation providers after Taxonomy is the
   canonical owner.
5. Flex is the only runtime custom-fields engine; `taxonomy.category` opts in rather than rebuilding
   definitions/validation/localization/transport.
6. Built-in business invariants remain normalized owner fields even for Flex-enabled entities.
7. Preserve category UUIDs during consumer backfills where possible.
8. Never drop legacy category data before deterministic backfill and read/write cutover evidence.
9. Media owns binary lifecycle; Taxonomy/Flex store typed Media references.
10. Every slice starts from fresh `main`, stays narrow, and fixes only failures caused by its own
    boundary.

## Final production / mounted validation — DEFERRED

Production/deployment evidence is intentionally collected only after the remaining source/backend
implementation queue is exhausted. A live deployment, maintainer credential, mounted browser fixture
or observed tenant rollout does not keep an otherwise complete implementation slice open. Future
production-only checks are appended to this section instead of being inserted into the CAT cursor.

Repository-executable engineering gates are **not** deferred: focused tests, source verifiers,
migration compatibility, PostgreSQL evidence and other CI/runtime checks that can run against an
isolated test environment remain part of the slice that changes their boundary.

### PROD-CAT-1 — Forum Category mounted multilingual/RTL evidence — DEFERRED

Retain `.github/workflows/forum-category-taxonomy-browser-evidence.yml` and execute a successful
`workflow_dispatch` from `main` only after a prepared Taxonomy-backed Forum admin/storefront fixture
and authenticated GitHub environment exist. The run must execute, not skip, the mounted multilingual/
RTL job and cover requested/effective locale fallback, canonical localized routes, hierarchy/order,
presentation and alias redirect.

**Done when:** the successful mounted run URL/ID and exact `main` head SHA are retained as final
production-validation evidence. Until then the browser packet remains
`source_ready_maintainer_execution_pending` without reopening TAXONOMY-CAT-5.

## References

- [`DECISIONS/2026-08-22-taxonomy-category-flex-ownership.md`](../../../../DECISIONS/2026-08-22-taxonomy-category-flex-ownership.md)
- [`docs/architecture/taxonomy-flex-category-platform-plan.md`](../../../../docs/architecture/taxonomy-flex-category-platform-plan.md)
- [`docs/route-registry-recovery.md`](./route-registry-recovery.md)
- [`../README.md`](../README.md)

## Category Media retention continuation (2026-12-15)

The owner entity reads the staged assignment columns. Legacy mutation and
Category deletion paths check protected detachment inside the canonical Category
transaction, before destructive cleanup/evidence; protected removal is refused
while the SQL fence stays active. Existing unprotected writes still work.
The regression is authored but not compiled or run. Next: wire a typed committed
detachment event and named replay-safe Media consumer together, then enable the
confirmed-retain writer, coordinated fence replacement and backfill. The ADR
remains Proposed; there is no active retention guarantee.

The sealed detachment event and named acknowledged Media release handler are
now prepared in source. Their exact identity is the assignment UUID; the
handler confirms absence after release through the selected Media pair. The
boot-owned listener binding, Media authorization, transactional publisher and
coordinated writer/fence replacement still need activation together. Digest
regeneration and runtime verification remain pending; existing slots remain
unprotected and the SQL fence is unchanged.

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

The staged owner preparation now binds a nonnegative exact presentation revision,
tenant/category identity and both slot generations before external retention.
It allocates independent UUIDs for changed nonempty slots, validates only
changed images, confirms every candidate before returning the opaque preparation,
and checks the same snapshot under the canonical Category lock. Unchanged
protected slots keep their UUID; unchanged legacy nonempty slots require the
explicit backfill. The legacy writer/delete guard uses the same exact detachment
calculation. At this preparation stage no SQL assignment write or event publication was
enabled; the subsequent writer stage is recorded below. Regression definitions are unrun.

Preparation also binds the canonical scope/key, checks tenant context before Media access, and tests partial confirmation failure. Generic retained preparation is restricted to full-scope global Categories; scoped module preparation is separate.

The staged retained writer now consumes the opaque preparation, including its
normalized presentation input, and rechecks the exact owner and slot snapshot
under the Category lock. It shares the existing presentation CAS, persists
asset and assignment IDs together, verifies the saved row, and appends each
removed assignment through the transactional Events write-once API with the
assignment UUID as envelope ID. A savepoint rolls back presentation and event
writes together on error. No Media calls occur inside it. The SQL detachment
fence remains installed and no live command invokes the staged writer; module
membership admission, all-writer/deletion integration, digest regeneration,
backfill, reconciliation and cutover remain pending. Source tests are unrun.

Category hard-delete now captures exact protected generations under the owner
lock, verifies Category/presentation absence after the owner delete and uses
the same transactional write-once detachment publisher as presentation updates.
Generic and cleanup-backed service deletes use their selected Events bus and
roll back on a publication failure. Bare transaction-bound module term/leaf
deletes have no admitted Events authority and refuse protected assignments;
Product already refuses any thumbnail or cover in its deletion preflight and
locked command, so its existing policy is unchanged. No synchronous Media
call is added. The temporary SQL fence still blocks protected deletes in
deployed schemas. Test-only fence removal exercises the staged path. All
writer/provider admission and tenant-wide cascade handling, backfill,
reconciliation, digest regeneration and production verification remain open.

A staged tenant-scoped backfill scans only nonempty slots without assignment
IDs in bounded UUID order (maximum 100 Categories). It retains and confirms
only missing generations, preserves the existing asset and presentation fields,
and commits each Category through the shared locked CAS writer. Failed
candidates stop the page and are not advanced past the last committed cursor.
Committed rows are skipped on retry; an uncommitted or ambiguous attempt can
leave conservative orphan holds. This stage allocates fresh IDs for a new
attempt; durable resume of uncommitted candidate IDs is not implemented and
requires reconciliation before activation. No public-image visibility check
is imposed on historical assets: the selected Media owner must confirm the
exact hold or the candidate remains unprotected. No runtime caller is wired.
Only run during the coordinated maintenance window; do not infer readiness
from a completed page or skip failed candidates. The SQL fence remains.
Source regression definitions are unrun.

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

The staged permanent generation identity guard adds a single owner-local
append-only registry for committed assignment UUIDs across both slots and
all tenants in the Taxonomy database. A transactional unique primary key
serializes concurrent claims, and triggers reserve new IDs only on actual
presentation insertion/update. Retired IDs remain reserved; unchanged
generations cannot be rebound to another owner or asset. Migration seeding
fails on invalid/duplicate protected assignments, rather than guessing a
replacement. Rollback refuses to discard any committed identity history.
SQLite normalizes UUID representations and rejects protected-row replacement
and conflict-policy bypasses. The registry records committed identity use,
not Media hold evidence, pending retain attempts, or release authority.
The original detachment fence is unchanged. PostgreSQL migration locking
and registry storage growth need deployment review; the new race and
rollback regressions are unrun. No retention activation is implied.

Staged retain recovery now writes pending per-slot candidates to an owner-local
journal before any retain I/O, under the canonical Category lock (SQLite
reserves its writer first). Exact normalized intent, actor, owner incarnation,
prior revision and generations determine retry identity; another intent does
not adopt the hold. Both candidate rows are reserved in one transaction.
A reauthorized retry confirms the same IDs through Media's assignment-scoped
receipt and live lookup. The local writer consumes pending rows atomically
with the presentation and Events; an outer rollback keeps them pending.
Stale owner snapshots and completed rows cannot be replayed. No journal
entry is a detachment fact; no automatic release, expiry, or abandonment
is enabled. A terminal Media failure may require explicit authorized recovery
rather than endless replay of a finalized receipt. Historical pending rows
from a losing intent remain conservative evidence for quiescent reconciliation.
Journal inventory/administrative resolution and cutover remain open; migration
rollback refuses to discard any journal evidence. Existing transports and
the temporary SQL fence remain unchanged. Source regressions are unrun.

Embedded tenant hard-delete admission is now conservatively fenced by each owner when the local `tenants` relation exists at migration time. Taxonomy refuses deletion with legacy/protected Media slots or any retain journal history (including committed attempts until explicit retirement evidence is available). Media refuses native tenant cascades with live `taxonomy` holds. PostgreSQL uses nonwaiting relation/parent locks, read-committed visibility and RLS checks for parent admission; SQLite serializes writes. PostgreSQL tenant TRUNCATE is refused. New local Media-bearing rows/attempts cannot target a missing tenant. No cross-owner private-table query, synchronous release, or automatic tenant purge is added. Extracted profiles or a later-installed Tenant schema require separate coordinated retirement admission and verification; absence of a local trigger is not proof of safety. Existing temporary slot fence remains. Regression definitions are unrun.

Staged administrative journal inventory now exposes a bounded, tenant-wide
read-only Taxonomy service page with assignment UUID keyset continuation.
It distinguishes pending attempts whose recorded owner and presentation
snapshot still match, stale pending attempts, committed history and malformed
evidence. It returns no stored intent or actor payload. The owner and
presentation reads are observational, not a distributed or locked snapshot;
no state grants release authority or proves a current Media hold. Administrative
resolution, terminal-receipt recovery, transport wiring and tenant retirement
remain open. The temporary SQL fence is unchanged. Regression definitions
are unrun.

Staged administrative retirement now fences an exact pending candidate group
under the Category lock and preserves all original journal rows and the
admitted operator identity. Both slots retire atomically; committed or
previously used generations are refused. Retiring an already retired ID is
idempotent and cannot affect a successor. A separately authorized retry of
the same intent reserves fresh IDs; previously prepared writes fail the
journal completion CAS. Inventory reports Retired separately. Retirement
does not cancel in-flight Media I/O, release a hold, prove absence, bypass
membership authorization, or allow physical tenant deletion. Retired
generations may still hold assets and must remain in reconciliation evidence.
Deleted-category retirement, proof-bound hold cleanup, administrative transport,
and production verification are still open. Rollback refuses to discard
retirement evidence. Source regression definitions are unrun.

Staged administrative cleanup accepts only an exact retired, never-committed
journal identity, checks the permanent assignment registry and live slot
absence, and mints an opaque Taxonomy proof for the selected Media cleanup
port. The explicit Distribution maintenance adapter requires prior deployment
admission of the permanent Media generation fence; ordinary port presence
does not establish this. It uses a separate stable cleanup receipt key and
confirms current absence after release. No database transaction crosses Media
I/O. A failed/unknown result leaves Retired; a successful confirmation records
the operator in the journal and inventory reports Released. Replay after a
local unknown commit is safe under the same admitted authority. Already
retired identities can be cleaned even if the Category is gone; retirement of
previously unretired deleted-category attempts remains open. Released history
is not current Media evidence after an authority change/restore and does not
permit tenant deletion. Migration rollback refuses to discard cleanup evidence.
No admin transport, automatic runtime activation, or old-writer cutover is
enabled. Source regression definitions are unrun.

Administrative retirement now also admits Pending attempts whose Category
has been physically deleted. The ordinary Category row lock remains canonical
for existing owners. The missing-owner PostgreSQL path takes a nonwaiting
term-table write fence, requires read-committed isolation and complete owner
visibility, and rechecks the global term identity; SQLite reuses the existing
writer reservation. A replacement or conflicting owner is refused. The
journal group is then reloaded and retired atomically, with permanent
assignment history and live-slot checks. Missing-owner observation itself
never authorizes release; the existing proof-bound cleanup still requires
durable retirement and an admitted Media generation fence. Regression source
covers deletion, tenant mismatch, old prepared write refusal, group retirement
replay and cleanup after an unknown result. PostgreSQL contention and runtime
execution are unverified. No tenant-deletion barrier is removed.

## Channel-owned SEO public route language selection (2027-01-01)

Public Category SEO resolves its neutral publication policy before reads.
The existing Taxonomy owner materializer selects only an exact admitted
translation, omits categories without one, and filters disabled translation
inventory and alternate slugs. Route keys use the same configured candidate
order, retaining ambiguity refusal and tenant binding. Product-owned
Category SEO copy and cover use the selected effective locale; no new
Tenant/Channel package edge or duplicate Category owner is introduced.
Independent and strict hierarchy authoring reads retain their existing
semantics.

53 scoped Taxonomy cases passed, including actual SQLite configured fallback, exclusion of a disabled alias and owner category projection.
