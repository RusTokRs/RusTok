# Taxonomy Crate API Specification

## Public Modules
- `dto`: Input and output data transfer objects (`CreateTaxonomyTermInput`, `TaxonomyTermResponse`).
- `entities`: SeaORM entity definitions for taxonomy terms, categories, and translations.
- `error`: Strongly typed domain error variants (`TaxonomyError`, `TaxonomyResult`).
- `migrations`: SeaORM migration chain for taxonomy schemas and route keys.
- `module`: Lifecycle descriptor `TaxonomyModule` implementing `RusToKModule`.
- `module_term_mutation`: Transactional mutations for module-scoped taxonomy terms.
- `seo_targets`: SEO target provider implementations for taxonomy categories.
- `services`: Domain service layer (`TaxonomyService`) for taxonomy management.
- `translation_target`: Registration and provider for multi-locale term translation.

## Platform Capability Bindings
- **RusToKModule Implementation**: `TaxonomyModule` in `src/module.rs`
- **Module Slug**: `taxonomy`
- **Module Name**: `Taxonomy`
- **Module Kind**: `ModuleKind::Optional`
- **Module dependencies**: `["events"]` for global Tag invalidation. Shared owner-operation receipts use the platform SQL receipt schema.
- **Permissions**:
  - `TAXONOMY_CREATE`
  - `TAXONOMY_READ`
  - `TAXONOMY_UPDATE`
  - `TAXONOMY_DELETE`
  - `TAXONOMY_LIST`
  - `TAXONOMY_MANAGE`
- **Runtime Extensions**:
  - `TaxonomyCategorySeoTargetProvider` registered via `rustok_seo_targets::register_seo_target_provider`.
- **Database Migrations**: Sea-ORM migrations defined in `src/migrations/mod.rs` (including route key registry and owner hierarchy migrations).

## Domain Collaborations
- **Locale**: Resolves localized terms with the platform helpers in `rustok-api::locale`.
- **Events** publishes targeted global Tag reindex requests through the host-selected writer. The embedded translation provider supplies the writer and the Blog and Forum attachment sources.
- **SEO & Translation Targets**: Implements targets for hierarchical category SEO and multi-locale term translations.
- **Downstream Consumers**: `product`, `groups`, `forum`, `blog`, `profiles`, and `comments` use Taxonomy categories, tags, or terms. Distribution composes the Product and Groups native adapters from these Taxonomy owner methods.

## Minimum Contract Set
- `rustok-taxonomy-ports::TaxonomyTermNamesReadPort`: Bounded tenant-scoped name
  resolution with embedded and authenticated gRPC providers. Missing and
  foreign-tenant IDs are both omitted. The caller, deadline, and requested
  and fallback locales are validated even for an empty batch; a valid
  empty batch avoids storage. The standalone `rustok-taxonomy-service`
  binary serves this read profile.
- `rustok-taxonomy-ports::TaxonomyAttachedTagNamesReadPort`: Bounded tenant-scoped Tag vocabulary snapshots, with the canonical `TaxonomyOwnerTermNames` locale-chain resolution. Trusted service/system claim and deadline are required; foreign and missing IDs are omitted. This storage-free contract serves the Profiles read path. Its portable TaxonomyOwnerTermNames also exposes an exact candidate-chain selection that returns no name rather than substituting a platform/first-available/canonical label. The native owner reader materializes the same kind-bound vocabulary on a caller-supplied connection; Forum selected publication uses only the admitted exact candidates.
- `TaxonomyService`: Canonical dictionary service for managing shared and module-local terms.
- `TaxonomyOwnerReader` & `TaxonomyOwnerCategoryReader`: Read ports for owner categories and term hierarchies. Strict Category publication uses the same canonical materializer as existing scoped SEO reads; exact requested identity and full hierarchy are validated before rows without a configured saved translation are omitted.
- `TaxonomyCategoryRevisionPort<T>`: selected native revision and identity contract, including bounded inventory and exact scoped CAS. See [Category owner contracts](ports/src/category_owner.rs).
- `EmbeddedTaxonomyOwnerPort::ensure_module_tags_in_tx`: resolves existing
  terms in the selected tenant's module scope, then in that tenant's global
  scope, before creating a module-scoped term. Reusing an existing term
  preserves its ID, and each resolved ID appears once per batch. New terms
  and their localized copies are written in the supplied transaction. The
  consuming owner must roll back on failure; Taxonomy does not commit
  independently or promise a remote write equivalent. PostgreSQL serializes
  nonempty tag-ensure batches for the same tenant before resolving or locking
  tag rows. The fence is shared across module scopes because they can resolve
  the same global tags. The operation retains first-occurrence order; call it
  before locking Taxonomy tag rows in the aggregate transaction.
- `TaxonomyOwnerReader::load_scoped_terms_in` and `TaxonomyService::resolve_term_id_for_module_in` read scoped vocabulary in the consuming owner's transaction.
- `sync_module_category_copy_in_tx` synchronizes localized copy and hierarchy while retaining presentation state and extending owner-managed route history.
- `TaxonomyOwnerReader::load_terms_for_module_in` and `load_term_ids_for_module_in` read global and module terms on the caller's connection.
- `TaxonomyService::delete_module_category_with_cleanup` preserves the callback's typed error while rolling back the canonical delete on refusal.
- `move_module_category_in_tx` moves a module-owned Category under the hierarchy writer lock, validates the candidate graph, normalizes both affected sibling sets and advances the canonical owner revision for every category whose parent or position actually changes. The consumer owns authorization, expected-revision/sibling-snapshot admission, policy checks and transactional events.
- `delete_module_leaf_category_in_tx` shares canonical deletion evidence with the existing command, compares a positive owner revision, requires a leaf, compacts siblings and calls explicit host cleanup in the caller transaction. The caller owns authorization and must roll back on every refusal.
- `TaxonomyCategoryDeleteCleanupPort<T,E>` (published in Taxonomy ports): selected attached-capability cleanup inside the canonical Category delete transaction. Taxonomy owns hierarchy and sibling compaction; the collaborator cleans only capability-owned state. Generic `delete_term` and `delete_module_term_in_tx` refuse Category.
- `TaxonomyTranslationTargetProvider`: Handles exact-locale translation synchronization and change tracking.

### Input DTOs/Commands
- `CreateTaxonomyTermInput`: Name, slug, scope type (Global vs Module), scope value, parent term ID, aliases.
- `UpdateTaxonomyTermInput`: Partial metadata updates, placement reordering, and translation updates.
- `SyncModuleCategoryInput`: Synchronizes external module-owned categories into the taxonomy tree.
- `SetTaxonomyCategoryPresentationInput`: Icon key, color, and media asset attachments.

### Domain Invariants
- **Scope Isolation & Precedence**: Module-scoped terms take precedence over global terms for owner modules.
- **Module Category mutation admission**: Generic `set_category_placement` and
  `delete_category_with_cleanup` admit global categories only. Module-owned
  categories require their owner's authorized command and the existing scoped
  transactional hierarchy/delete helpers. Generic read behavior is unchanged.
- **Hierarchy Depth Bounds**: Maximum category hierarchy depth enforced by `MAX_TAXONOMY_CATEGORY_DEPTH`.
- **Cycle Prevention**: Moving or parenting categories enforces strict cycle detection (`candidate_hierarchy_rejects_cycle`).
- **Route Key & Slug Storage Bounds**: Route keys bounded to 120 characters, scope values to 64 characters.
- **No Shadowing Conflicts**: Aliases and translation slugs cannot shadow another term's canonical key or alias within the same scope.

### Events / Outbox Side Effects
- `DomainEvent::TaxonomyTermCreated { term_id }`
- `DomainEvent::TaxonomyTermUpdated { term_id }`
- `DomainEvent::TaxonomyTermDeleted { term_id }`

### Errors / Failure Codes
- `TaxonomyError::NotFound`: Target taxonomy term or category does not exist.
- `TaxonomyError::DuplicateSlug`: Slug collision within the same tenant and scope.
- `TaxonomyError::CycleDetected`: Attempted circular category parent assignment.
- `TaxonomyError::HierarchyDepthExceeded`: Category depth exceeds platform limit.
- `TaxonomyError::Validation`: Input validation or route key format failure.
- `TaxonomyError::Database`: Storage failure.

### Transactional module route and strict hierarchy readers

- `TaxonomyService::resolve_term_route_for_module_in<C: ConnectionTrait>` resolves
  the route registry and alias identity on the same supplied connection/transaction.
  The existing pool-based method delegates to it; locale/module/global precedence
  and alias provenance are unchanged. Both route and ID readers validate the
  120-character maximum after normalization, before querying the registry.
  Empty normalized keys and valid unmatched keys still return no match.
  Consumers still authorize their own binding.
- `TaxonomyOwnerCategoryReader::load_module_category_parents_in_strict` verifies
  every selected ID is a tenant-local Category in the exact module scope and has
  an explicit hierarchy placement. Duplicate IDs return Validation; missing or
  wrong-scope membership/placement returns Conflict, never synthetic roots. Empty
  selection remains empty. It does not require a translation or alter the generic
  legacy root-default placement reader. Full-graph cycle/depth validation belongs
  to the consumer taking the whole-tenant snapshot or the hierarchy write owner.
- The server's Forum adapter consumes these APIs without importing Taxonomy
  persistence entities or creating a Taxonomy -> Forum dependency. Its real-owner
  transaction/rollback tests and the strict-reader missing-placement regression
  are authored but unexecuted until a Rust-enabled environment runs them.

## Staged Category Media retention

`TaxonomyCategoryMediaRetentionPort::retain_confirmed` is the narrow owner-side
contract for an already authorized, newly allocated slot identity. A success
requires current exact hold confirmation. It is not a local presentation commit,
public delivery guarantee or release authorization. No active writer uses it yet.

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
