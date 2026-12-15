# Durable Media retention for Taxonomy Category presentation

- Date: 2026-12-15
- Decision status: Proposed
- Implementation status: In progress
- Owners: rustok-taxonomy and rustok-media maintainers; Product and other Category consumers
- Extends: [Product image Media reference retention](./2026-10-17-product-image-media-reference-retention.md), [Owner-local operations](./2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md), [Contract-first Fluid Architecture](./2026-12-13-contract-first-fluid-architecture.md)
- Supersedes: None
- Superseded by: None

## Context

Taxonomy owns the thumbnail and cover in `taxonomy_category_presentations`.
The generic presentation writer and Product image adapter validate public Media
delivery before a local presentation CAS. That read does not retain the asset.
Media can delete it between validation and commit or after commit. Product image
holds protect `product_images` only; they cannot represent a Taxonomy slot.
The same risk applies to two slots sharing one asset and to category deletion.

## Decision

Reuse Media's existing durable reference protocol. Give each committed thumbnail
or cover assignment its own server-allocated, never-reused UUID. Taxonomy owns
the attachment and its identity; Media owns the exact hold. Acquire and confirm
the hold before publishing an assignment. Release replaced or detached holds
only on positive evidence of committed removal. The host selects paired Media
admission and retention ports from the same authority. No new delivery backend
or Product-specific retention queue.

## Sources of truth and ownership

Taxonomy owns slot state, attachment identity and presentation revision. Media
owns assets, public delivery and the durable hold keyed by tenant, owner module
`taxonomy`, assignment UUID and asset UUID. Product owns consumer membership
and its authorization, not the hold. Distribution may compose the owner ports;
no cross-owner private-table access or embedded fallback for a selected remote
Media authority. SEO and storefront URLs remain derived projections.

## Invariants

### Allowed states

- An empty slot has no live assignment; a populated protected slot has its own
  exact matching hold. Two slots sharing an asset have distinct assignment IDs.
- An unchanged attachment keeps its identity when presentation text changes.
- A failed or ambiguous local commit may leave a conservative orphan hold until
  reconciliation. It must never cause early release.

### Forbidden states

- Using a Category ID, slot name, revision or asset ID alone as a reusable hold
  identity. In particular A → B → A must allocate a new identity for the last A.
- Using a Product image reference identity or accepting a client-supplied UUID.
- Publishing an unconfirmed hold, treating a historical receipt as live proof,
  or releasing a potentially live or provisionally retained attachment.
- Requiring synchronous Media availability to clear an existing slot or delete
  an otherwise admissible Category.

## Non-goals

No changes to upload transport, SEO routes, image rendition, hierarchy,
Product image retention, frontend contract, or category deletion policy.
No distributed SQL transaction and no new module-specific outbox.

## Data, transaction, and concurrency boundary

After owner admission and public-image validation, allocate assignment IDs for
changed nonempty slots and retain them using the selected Media owner. Confirm
current holds by exact lookup before the local write. A resumable idempotent
attempt must preserve its prepared IDs and may not replay a released generation.

Serialize the local mutation on the canonical Category row. Revalidate Product
membership where applicable and presentation CAS/slot identity under the
existing lock order. Persist slot UUID and asset together and preserve the other
slot. Capture removed assignment facts in the same transaction. A losing writer
must not release its candidate during unwind. Clear and deletion capture removal
without synchronous Media calls; existing Product deletion blockers still apply.
All canonical writers, including generic Taxonomy presentation and deletion,
must participate before enforcement.

## Context dimensions

Tenant, actor, delegation, effective module policy, trace, deadline and attempt
identity come from admitted context. Locale and channel affect public delivery,
not hold identity. Timezone and currency do not participate. Media must authorize
the exact Taxonomy owner namespace for retain, confirm and release.

## Events and projections

Use the selected transactional Events writer to publish a typed committed
detachment fact only when the named Media release consumer and replay contract
are wired. The consumer releases the exact old hold and acknowledges only after
confirming its absence. Never release based on a single orphan scan. Provide
bounded owner reconciliation for missing, mismatched and orphan holds; repair
requires positive removal evidence or authorized quiescent recovery. No search
or SEO projection is authoritative for retention.

## Failure semantics

Missing or inconsistent retention authority refuses new assignments. Timeout or
unknown commit leaves the candidate conservatively retained. A failed asynchronous
release must not report a committed local clear as failed. Missing public
delivery omits the image; a hold is not a visibility or delivery guarantee.

## Migration and cutover

Use new migrations, not edits to shipped migrations. Add assignment identities
and paired-slot constraints in a staged rollout. Before enforcing, quiesce old
writers and destructive Media operations for the cutover, inventory legacy
references, retain and confirm each existing assignment, and reconcile exact
coverage. Do not silently clear missing assets or guess their identities. Enable
enforcement only with all writers and the release subscriber wired; verify both
embedded and admitted remote Media profiles. No readiness claim from nullable
columns, descriptors or partial code. Rollback must not allow unprotected writes.

## Alternatives considered

Read-only public validation cannot prevent deletion. Category-level or asset-level
stable reference IDs have ABA hazards. A foreign key into Media storage does not
work with independently deployed owners. Copying the Product release queue
would duplicate durable delivery without a new requirement.

## Verification

Require PostgreSQL integration for retain/delete races, concurrent replacements,
same-asset dual slots, A → B → A, repeated and ambiguous attempts, failed release
and replay, clear without Media, category deletion, tenant isolation, and
legacy backfill/reconciliation. Verify actual Media hold identity and deletion
refusal through each admitted profile. Source-only checks do not prove runtime
coverage.

## Consequences

This proposal introduces a cross-owner lifecycle contract, not active retention.
Until accepted and implemented with the complete cutover, existing Category
image commands remain public-image validation plus local CAS only.

### Source preparation (2026-12-15)

The additive Taxonomy migration introduces nullable assignment slots with
nonempty-asset, non-nil and same-row distinctness constraints. It intentionally
leaves all current rows and writers unprotected; no IDs are populated by the
migration or exposed by the existing editor. The storage checks do not prove
Media ownership, cross-row uniqueness, ABA fencing or retention. Rollback refuses
to drop populated slots. Do not populate them outside the coordinated writer and
retention cutover. The proposal remains unaccepted; enforcement is not enabled.

The staged confirmed-retain port and Distribution adapter now exist. The adapter
uses one supplied Media read/write pair, assignment-scoped command identity and
exact current lookup after receipt validation. It is not registered or called by
existing writers. Host authority pairing and authorization, local slot commit,
committed-detachment delivery and backfill remain required before activation.

The staged host publication checks an explicit deployment binding against the selected public image and asset read/write instances. No deployment seeds it by default. A temporary storage fence prevents reassignment or deletion of populated slot identities (including cascading category deletion) until the coordinated detachment writer and subscriber are installed. Protected-slot clear/delete are intentionally blocked during preparation; no production slot is populated by these stages. Replace the temporary fence only as part of complete cutover. Existing unprotected rows remain writable.

Owner persistence now includes the staged nullable assignment identities. Legacy
presentation CAS and Category deletion check protected detachment while holding
the Category lock, returning a domain conflict before destructive work. This is
an additional source guard, not an Events writer or release consumer. The SQL
fence and proposed status remain unchanged; no verification has run.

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

Media now serializes Taxonomy retain/release on a permanent exact generation
row, even before the first hold exists. An authorized release retires that
generation in the same transaction as exact hold deletion (including when
already absent). Late fresh retain commands and tuple rebinding are refused;
historical retain receipts may replay but do not restore a hold. Other owner
namespaces keep their existing behavior. The migration seeds current Taxonomy
holds and refuses rollback with any generation history. Generation rows have
no tenant/asset cascade. Quiesce old Media writers before migration/cutover;
pre-migration release receipts do not prove retirement and require a fresh
authorized release operation identity. This is not administrative release
authority: Taxonomy must still prove local retirement and authorize the exact
generation before invoking the Media release port. No cleanup caller or
runtime activation is added. SQLite regression source is authored; PostgreSQL
concurrency and real remote execution remain unverified.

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
