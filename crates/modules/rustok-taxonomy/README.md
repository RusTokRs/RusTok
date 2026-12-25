# rustok-taxonomy

## Purpose

`rustok-taxonomy` owns the scope-aware taxonomy dictionary for RusToK.

See [CRATE_API.md](CRATE_API.md) for the verified public crate API specification and platform capability bindings.

## Responsibilities

- Provide tenant-scoped taxonomy terms that can be either shared across modules or limited to one module.
- Keep canonical term identity separate from localized names and slugs.
- Fence translation and alias ownership by the term tenant in storage; a
  forward upgrade refuses pre-existing mismatches without rewriting data.
- Own taxonomy storage (`taxonomy_terms`, `taxonomy_term_translations`,
  `taxonomy_term_aliases`, `taxonomy_translation_changes`) and migrations.
- Expose CRUD/list/lookup services for shared and module-local taxonomy terms.
- Provide transaction-aware helpers for domain modules that need to resolve or create module-local terms inside their own write transactions.
- Reuse the platform multilingual locale/fallback contract so blog/forum/pages-style locale handling stays consistent.
- Publish `TaxonomyTranslationTargetProvider` as the registered `taxonomy/term`
  exact-locale provider. It owns snapshots, field policy, validation,
  revision/CAS apply, exact progress, and an append-only owner change cursor.
- Use the shared SQL receipt ledger under owner slug `taxonomy` for
  Translation-target apply while retaining Taxonomy authorization, validation,
  and business-write ownership.
- Global Tag label and slug changes and deletions publish targeted Search reindex
  requests for attached Blog posts and Forum topics. The owner ports resolve
  attachment IDs before deletion can cascade. Search also refreshes a topic's
  dependent reply documents.

## Interactions

- Depends on `rustok-core` for module contracts and permission vocabulary.
- Uses `rustok-api::locale` for normalization and fallback. Reindex events use
  the host-selected transactional publisher. Owner-operation receipts still use
  `rustok-outbox-storage` in the Taxonomy transaction.
- The PostgreSQL host composes global Tag writes with the selected Events writer
  and the registered Search source ports.
  Lookups and module-scoped term operations can use `TaxonomyService::new`.
  Translation reaches Taxonomy through `rustok-translation-targets`.
- Already backs forum topic tags through forum-owned `forum_topic_tags`.
- Already backs blog tags through blog-owned `blog_post_tags`.
- Already backs product tags through product-owned `product_tags`.
- Already backs profile tags through profile-owned `profile_tags`.
- Is the shared vocabulary layer for `blog`, `forum`, `product`, `profiles`, and future modules
  while leaving entity-term relation tables module-owned.

The `rustok-taxonomy-ports` package publishes the tenant-scoped name read port
used by Product for catalog projections. The in-process provider uses the
canonical Taxonomy locale resolution.

The standalone process also exposes the optional typed
`ProductCategoryParentsService`. Set a separate
`RUSTOK_TAXONOMY_PRODUCT_CATEGORY_PARENTS_GRPC_BEARER_TOKEN` to enable it.
It uses the configured service tenant allowlist but rejects the term-name
credential. A single bounded read returns the exact requested Product category
memberships and parents (including validated parents outside the request).
Missing terms, placements and wrong module scope fail closed. No translation
lookup or write capability is granted by this RPC.


## Standalone term-name service

Run on an externally migrated PostgreSQL database with access to the Taxonomy
term and translation tables.

```sh
cargo run -p rustok-taxonomy --features service --bin rustok-taxonomy-service
```

Set `RUSTOK_TAXONOMY_DATABASE_URL`, `RUSTOK_TAXONOMY_TERM_NAMES_GRPC_BEARER_TOKEN`
and `RUSTOK_TAXONOMY_TERM_NAMES_GRPC_TENANTS` (one to 128 distinct tenant UUIDs).
Set `RUSTOK_TAXONOMY_SERVICE_TLS_CERT_PATH` and
`RUSTOK_TAXONOMY_SERVICE_TLS_KEY_PATH` together. The default bind is
`127.0.0.1:7446` and `RUSTOK_TAXONOMY_SERVICE_BIND` overrides it. For local
testing, `RUSTOK_TAXONOMY_SERVICE_ALLOW_INSECURE_LOOPBACK=true` permits HTTP
on an IP loopback address. The credential grants only tenant-scoped term names.
Product selects the service in its standalone catalog configuration.
[Product service configuration](../rustok-product/README.md#standalone-service-configuration)

## Entry points

- `TaxonomyModule`
- `TaxonomyService`
- `TaxonomyTranslationTargetProvider`
- `dto::*`
- `entities::*`
- `migrations::*`

See also `docs/README.md`.

### Transaction-preserving Forum host adapter

The joint Forum+Taxonomy server distribution now registers an in-process adapter
at the composition root. Taxonomy does not depend on Forum. The adapter delegates
sync/owned alias history, hierarchy mutations and tag writes to owner APIs inside
the supplied transaction. `resolve_term_route_for_module_in` also reads route and
alias provenance on that exact connection; the strict module parent reader rejects
missing/wrong-scope Categories or missing placements rather than inventing roots.
See [CRATE_API.md](CRATE_API.md#transactional-module-route-and-strict-hierarchy-readers).

### Known Limitations / Pending Implementation

Category Media assignment identities are represented in owner persistence; legacy
presentation and Category deletion commands reject protected detachment under the
Category lock. The database fence remains installed. The proposed retention ADR
is not active: no live command uses the staged assignment writer or publishes
detachment events; legacy backfill is not enabled. See [Category Media retention boundary](docs/README.md#category-media-retention-boundary).

The new strict-reader regression and server real-owner adapter tests are authored,
not compiled or executed in the current environment (Cargo absent). Full migration,
PostgreSQL contention and mounted Forum/SEO/Search/native paths remain acceptance
checks. The adapter is shared-database/in-process only; it supplies no remote
provider or distributed transaction protocol. Track this follow-up in Forum's
[implementation plan](../rustok-forum/docs/implementation-plan.md).

### Category SEO route resolution

The generic Category SEO provider uses the canonical Taxonomy route-key registry for
localized slugs and historical aliases. It claims only the existing `/categories/`
and `/category/` route families, and resolves requested, tenant-default and platform
fallback locales in order. The generic route has no module scope in its path: if
more than one scope owns the same key at the selected locale, resolution refuses
rather than choosing a category or falling through to another locale. This does not
establish a public route family per module, HTTP redirect behavior, sitemap admission,
or hard-delete tombstone policy. Those remain pending; source regressions are unrun.

Product-scoped Categories load their exact effective-locale SEO copy through the
host-bound `ProductCategorySeoCopyReader`; other scopes keep their own Taxonomy
copy. The reader is required for Product targets. Explicit SEO overrides and
SEO template precedence are unchanged. This is an embedded source implementation,
not evidence of separate-process or mounted public SEO parity.

## Staged Category Media detachment delivery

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
