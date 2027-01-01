# `rustok-taxonomy` Documentation

`rustok-taxonomy` is the shared classification/vocabulary module of the platform. It owns canonical
term identity, localized route copy and scope rules while consumer modules retain their own entity-to-
taxonomy relations and domain policy.

The runtime implements Tags and Categories. The
[Category platform plan](../../../../docs/architecture/taxonomy-flex-category-platform-plan.md)
tracks consumer cutovers to Taxonomy-owned hierarchy and localized copy.

## Purpose

- publish the canonical shared classification contract;
- keep term/category identity, localized labels/slugs/descriptions, aliases and scope rules inside the module;
- own shared Category hierarchy and canonical presentation once the staged Category migration lands;
- provide domain modules with shared taxonomy identities without reverting to polymorphic shared product storage;
- expose Taxonomy entities such as `taxonomy.category` to the platform Flex capability when runtime custom fields are explicitly enabled.

Global Tag display changes use the registered Blog and Forum Search sources to
resolve linked IDs. Taxonomy writes those reindex requests in the term
transaction. The sources use the same transaction to read their own attachment
data while the term is locked. Search checks the current publication state
when it handles each request. The
[owner-local operations ADR](../../../../DECISIONS/2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md#pages-and-taxonomy-search)
defines deletion, replay and PostgreSQL admission.

## Public Category SEO

A scoped public Category target consumes the host's neutral exact language
admission before using the existing Taxonomy Category owner projection.
Only a translation in the configured chain can authorize target metadata
and a canonical route; disabled alternate slugs are omitted. Ambiguous
route ownership remains a miss, and independent editor inventory and
strict hierarchy reads are unchanged.

## Storage length boundaries

Taxonomy normalizes route and scope inputs before persistence. Canonical/localized
route keys and aliases are bounded to 120 characters after normalization, while
module `scope_value` is bounded to 64 characters after normalization. Mutation
and owner-read adapters reject values beyond these storage boundaries with typed
validation errors instead of leaking database failures or silently producing
unresolvable scope selectors.
## Scope

Current implemented scope:

- `taxonomy_terms`, `taxonomy_term_translations`, `taxonomy_term_aliases`, and
  append-only `taxonomy_translation_changes`;
- tenant-scoped term identity and `canonical_key`;
- scope contract for `global` and `module` terms;
- alias-aware lookup and module integration helpers;
- a global tag label change or deletion asks registered Blog and Forum
  projection sources for affected IDs. Taxonomy records the refreshes for
  those IDs through Events in the term transaction;
- the registered `taxonomy/term` Translation target: exact source/target
  snapshots, field policy, revision/CAS apply, exact progress, and opaque
  owner change-cursor repair;
- shared SQL owner-operation receipts scoped under
  owner slug `taxonomy`; Taxonomy still owns validation and its mutation
  transaction;
- no ownership over consumer relation tables such as `blog_post_tags`, `forum_topic_tags`,
  `product_tags` or future category binding tables.

Accepted Category target scope:

- `TaxonomyTermKind::Category`;
- shared parent/child hierarchy, ordering, cycle/depth invariants and category moves;
- localized category `name`, `slug`, `description` and aliases through Taxonomy;
- canonical category presentation such as icon/color and typed Media references;
- Taxonomy-owned Translation behavior for canonical category copy;
- explicit Flex opt-in for administrator-defined category extension fields.

Taxonomy must not own a generic polymorphic `owner_type/owner_id` attachment table. Shared category
identity/hierarchy and consumer attachment ownership are separate concerns.

## Localized tenant identity

The forward migration `m20261225_000020_enforce_taxonomy_localized_tenant_identity`
requires each translation/alias to reference the term by `(tenant_id, term_id)`.
It locks the write boundary and refuses mismatched retained data before making
any schema changes; reconcile existing inconsistent rows under the Taxonomy
owner contract before deployment. No row is deleted or reassigned. PostgreSQL
replaces the original single-column FKs with named composite keys, restricting
changes to referenced term identity and preserving cascading deletion. SQLite
uses local insert/update guards plus a referenced-parent identity guard over
its historical deletion FK. Rollback restores the previous enforcement only.
The scoped `localized_tenant_integrity` tests run a dirty/clean upgrade from the localized-schema prerequisites and
actual negative/positive storage operations on both backends. The Forum core
fixture exercises the complete published-plus-new migration chain.

## Integration

- `rustok-blog`, `rustok-forum`, `rustok-product` and `rustok-profiles` use Taxonomy as shared classification infrastructure;
- consumer attachment/binding ownership and public domain policy remain inside owning modules;
- canonical Category identity/hierarchy/localized copy migrates to Taxonomy instead of being reimplemented by each consumer;
- module adapters can read and replace or clear a Category thumbnail through the
  image-only presentation CAS. It requires exact tenant, module and canonical-key
  identity and full Taxonomy permission. It preserves cover/icon/color, validates
  only the assigned image through Media, and leaves Translation revisions alone.
  The calling Product transport still owns live structural-category admission;
  browser picker and transport wiring are not provided by this Taxonomy API;
- module-scoped Category reorder accepts **exactly** the existing siblings of the
  selected parent (no omissions or extra ids that would silently reparent a
  child); module-scoped sibling insertion shifts positions only for Category
  identities in that module, including the shared `parent_id = NULL` root
  partition;
- Blog and Forum tag orchestration enters Taxonomy through the transaction-aware service helper, so module-local term creation records the same revision and change evidence as direct Taxonomy writes;
- locale normalization and fallback use `rustok-api::locale`;
- `rustok-taxonomy-ports` publishes the authenticated term-name read adapter.
  Its listener delegates to `TaxonomyService`, with a credential-bound tenant
  allowlist and the same locale resolution as embedded reads.
- new taxonomy consumers must use explicit typed module-owned relation/binding tables rather than generic polymorphic attachment storage;
- custom fields are supplied by `flex`, not by a Taxonomy-local custom-field subsystem.

## Verification

`cargo test -p rustok-taxonomy --features service --test owner_read` exercises
the owner and gRPC provider on separate SQLite databases. To exercise both
standalone processes, run the Product PostgreSQL projection fixture with
`RUSTOK_TAXONOMY_TEST_SERVICE_BIN` set to the built Taxonomy binary and
`RUSTOK_MIGRATION_SMOKE_ADMIN_URL` set to a disposable PostgreSQL service.

```sh
cargo build --locked -p rustok-taxonomy --features service --bin rustok-taxonomy-service
cargo test --locked -p rustok-product --features service --test flex_schema_projection \
  postgres_imports_versioned_flex_schemas_across_databases -- --ignored --nocapture
```

Current baseline:

- `cargo xtask module validate taxonomy`
- `cargo xtask module test taxonomy`
- `cargo test -p rustok-taxonomy --lib`
- targeted tests for term CRUD, scope rules, alias lookup, consumer-module
  integration helpers, and exact Translation-target apply/replay/change cursor

Category migration adds focused evidence for hierarchy cycle/depth/order behavior, route identity,
tenant/scope isolation, exact locale/effective-locale projection, Translation CAS/progress, typed
consumer bindings and Flex Category extension.

## Related documents

- [README crate](../README.md)
- [Implementation plan](./implementation-plan.md)
- [Route registry recovery](./route-registry-recovery.md)
- [Taxonomy Category + Flex platform plan](../../../../docs/architecture/taxonomy-flex-category-platform-plan.md)
- [Manifest layer contract](../../../../docs/modules/manifest.md)
## Transaction-aware localized name reads

`TaxonomyService::resolve_term_names_in` accepts the caller's `ConnectionTrait` connection, so
consumer-owned aggregate transactions can project names for terms they just created without
committing first. Term and translation queries both retain tenant predicates and use that same
connection. Ordinary `resolve_term_names` delegates to this implementation on the service connection;
consumer modules do not read Taxonomy entities to assemble their responses. The owner-read
regression covers transaction visibility, foreign-tenant absence and rollback.
`TaxonomyOwnerReader::load_scoped_terms_in` and
`TaxonomyService::resolve_term_id_for_module_in` preserve the same connection for
scoped terms and localized route keys. Their existing pool-backed entry points
use those implementations.

## Category copy and presentation

`sync_module_category_copy_in_tx` writes localized copy and hierarchy on the
caller's transaction. Taxonomy retains existing aliases, appends the prior slug
on rename and keeps the canonical presentation row and revision intact.
Historical slugs stay reserved as aliases.
Product category translation uses this operation. Callers that own an exact
icon and color snapshot use `sync_module_category_in_tx`.

The `taxonomy/term` target takes the Category hierarchy lock followed by
the term row lock before checking translation revisions. It uses the same
route history rules as regular Category editing. Applying an approved slug
change keeps the previous localized URL as an alias.

## Translation inventory maintenance

The change journal and content-free inventory baseline cover all Taxonomy
terms within the tenant, including terms whose localized copy belongs to a
consumer module. Both require effective `taxonomy:manage` and
`translations:manage` authority. The journal retains deletion evidence after
the term is gone. The baseline includes active terms in every locale so a
rebuild for one locale pair preserves other terms.

The journal assigns a separate ordered position per tenant. PostgreSQL assigns
positions through a deferred trigger that holds the tenant's journal head row
until commit. SQLite assigns them inside its serialized write transaction.
Inventory sync and progress read the same position. This lets sync resume
after a later-started write commits ahead of an earlier-started write.

Migration `m20261124_000012_order_taxonomy_translation_changes` preserves the
existing entries and backfills their positions. A checkpoint issued before
the migration triggers one paginated replay of retained evidence. A downgrade
to code that only understands UUID cursors requires restoring the matching
Translation checkpoint with the database backup.

Discovery, exact reads, progress and patch operations enforce the registered
module owner's authorization. Discovery cursors refer to visible terms.
Owners supply tenant enablement and field policy. The embedded Blog owner
uses the Category and Tag editor limits and excludes Tag descriptions from
translation. Sparse patches preserve stored descriptions when the request
omits them.

## Category Media retention boundary

The [Category Media retention ADR](../../../../DECISIONS/2026-12-15-taxonomy-category-media-retention.md)
is proposed and not active. Current presentation admission validates public
Media references and rejects nil UUIDs in either slot before consulting the
validator. It does not establish a durable Media hold. Slot assignment identity,
confirmed retention, detachment delivery and legacy cutover remain open.

The additive assignment-slot migration is a schema expansion only. Existing
image/cover references remain unprotected with NULL assignment IDs. No active
writer or backfill may populate the slots before the complete retention cutover.
The migration rejects unpaired, nil and same-row duplicated assignment IDs and
refuses rollback when identities exist. These checks are not hold confirmation.

Owner persistence now reads the nullable assignment IDs. Legacy thumbnail/full
presentation updates and both generic and cleanup-backed Category deletes refuse
protected detachment as a domain conflict under the canonical Category lock.
Metadata-only updates retain both IDs. This is a temporary transactional guard,
not detachment delivery; the SQL fence remains installed. No Events publisher or
subscriber is activated, and the focused source regression is not executed.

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

### Optional Flex extension declaration

Taxonomy declares its Category entity through the portable Flex registry in its selected module registration hook. This adds no Flex owner runtime dependency, no mandatory central Flex UI and no new Category storage. Existing selected Category deletion cleanup remains atomic, including retained values when the tenant capability is disabled.
