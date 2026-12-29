# rustok-modules documentation

New to the crate? Start with the [architecture guide](./architecture.md) for
the subsystem map, the main command flows, and the invariants to respect
before changing durable behavior.

For third-party packages, follow the [lifecycle boundaries](../../../../docs/architecture/modules.md#extension-and-delivery-boundaries).
Modules decides admission based on verification evidence. Deployment
readiness, tenant policy and authorization for a particular execution
remain independent. [Profile checks](../../../../docs/backend/module-backend-verification.md#external-contract-evidence)
apply only to the operations claimed by the package.


Permission registration and serving selection (source only): the installer
now sends empty declarations to the RBAC admission/projection port as well.
A successful zero-key registration is `registered`; legacy `not_required`
remains a no-grants serving baseline and is not a seal witness. Fresh
activation and direct-predecessor rollback re-read the target's durable
permission registration under the serving fence and compare the observed
status in the activation CAS. Pending or contradictory permission-bearing
targets are rejected. Migration `m20261201_000224_require_sealed_permission_registration` conservatively resets old
`registered` acknowledgements to `pending`; drain old writers and replay
the original immutable admission commands to re-register from their stored
descriptors. Existing active selections, grants, revisions and receipts are
not rewritten. The status is still an owner-port acknowledgement, not
independent proof of grant continuity. Actual stable grant carry and rollback
reconciliation remain unimplemented; no old grant rows are copied by this
change. Regression execution is pending.

### Pending queue cancellation

The bounded predecessor-incompatible queue drain selects pending event and
schedule items in `(available_at, delivery_id)` order, up to the requested
clamped limit per queue. PostgreSQL uses nonblocking row admission
(`FOR UPDATE SKIP LOCKED`) and both database adapters recheck tenant,
installation and pending status on the actual update. A running or terminal
delivery cannot be overwritten by this cancellation path. The remaining
pending count is one statement snapshot across both queues, not a quiescence
certificate: locked pending rows, running work and concurrent producers must
still be reconciled by the owning transition before retirement. This service
does not authorize execution of retained predecessor work. The extended
SQLite regression is authored but unrun; PostgreSQL concurrent claim/drain
verification remains required.

## Purpose

This Core module owns the module platform control plane and artifact lifecycle.
The static operator registry obtains effective tenant intent inputs and
lifecycle revisions from one owner database snapshot, not from separately
timed reads. The exact settings read binds the settings document to its own
revision; an admin must not attach a newer registry revision to older settings.

Modules uses [`rustok-settings`](../../../libs/rustok-settings/docs/README.md) for
schema and value validation, including localization metadata. Modules owns
settings persistence, lifecycle claims, revisions, receipts and change events.

## Functional preset selection

The owner-only, read-only `module_preset_catalog` defines functional root sets and independent optional defaults; `ModulePresetCatalog::validate_against` checks complete trusted catalog membership, not active runtime state. Media is selected by all functional sets without becoming Core; Marketplace extends the Online Store roots. This does not assert universal asset integration. The owner now resolves explicit checkbox intent into deduplicated roots with typed reasons, rejects mandatory exclusions and contradictory selections, and checks the resolved graph for exclusions and explicit advanced opt-in. Additive selection preserves installed membership without implicit removal or re-opt-in for retained infrastructure. Exact version pins are checked against resolved versions without changing selected roots or package identity. The native host preview consumes these operations and the existing dependency traversal; this is not installer, HTTP, GraphQL or UI integration or runtime availability evidence. Source regressions and outstanding work are tracked in the [module presets plan](../../../../docs/modules/module-presets-plan.md).

## Owner regression schema

Full-chain isolated SQLite fixtures must provide the host composition table
before applying Modules migrations. The platform migrator normally installs
`platform_state` before the native-candidate intake migrations; SQLite checks
all trigger references when later tables are altered. Use the test-only
`migrations::install_sqlite_platform_state_fixture` for isolated owner
fixtures. It installs an empty table, not an active serving base or an
authorization bypass. Upgrade fixtures instead apply only the migrations
preceding the upgrade under test before seeding predecessor state.

Historical manual-stage report replay reads the exact stored receipt together
with its request and stage identity, revision count, and current status under
the owner transaction. It rejects missing, foreign, ambiguous, or inconsistent
outcomes. It never issues fresh manual approval for owner-evidence stages.

## Responsibility Zone

Maintenance object migration requires host-supplied storage and an explicit
transaction-backed authorizer via `ModuleControlPlane::artifact_data_object_migration`.
The owner freezes requests/inventory and reserves every opaque copy key durably
before create-only byte publication, verifies SHA-256 and size, and atomically
commits target references and terminal checkpoints. Pending namespace holds block
purge, writes, and serving-reference changes; exact reconciliation retains keys and
never age-deletes uncertain objects. Targets remain non-serving. Production fences,
PostgreSQL/kill-matrix evidence, separate full-manifest cutover, and safe orphan
collection remain open in the implementation and central rollback plans.

It owns marketplace release identity, digest-pinned package admission,
tenant-policy rules and the contracts for installation, activation, rollback,
capability grants and static-promotion admission. Persistence adapters and
owner transports are still being moved from the server. It does not own sandbox
implementation or Alloy source authoring.

OCI admissions and external ingress evidence use the installation scope and
release digest as their durable identity. Tenant reads and writes set the
owner transaction's tenant scope; executor-readiness lookups also require the
exact operation and installation. The scoped migration preserves existing
release and ingress evidence in a SQLite owner migration test. A PostgreSQL 16
transactional schema check also exercised the migration SQL, duplicate digest
across two tenant scopes, and tenant reads and foreign-tenant write rejection
with a non-bypass RLS role; the
transaction was rolled back. PostgreSQL owner-service execution and concurrent
admission and crash behavior still require verification.
The ignored owner-library test
`postgres_scoped_admission_migration_enforces_tenant_rls` can be run explicitly
with `RUSTOK_MODULES_TEST_DATABASE_URL` and a PostgreSQL role allowed to create
a schema and assume `pg_read_all_data`. It creates its schema within a rolled-back
transaction and checks the non-bypass role's tenant isolation.

### Durable replay identity

An idempotent retry is identified by its explicit durable scope and
idempotency key plus the command's semantic fields. Trace, correlation, and
free-text reason values are first-attempt audit and observability evidence;
they are stored where an owner receipt requires them, but changing them does
not make the same semantic command conflict. Actor is included only where the
owner explicitly defines it as a replay-principal or authorization boundary,
either in the lookup partition or in the semantic fingerprint. Structured
facts such as `reason_code`, policy revisions, expected revisions, evidence,
and target identities remain semantic. `src/idempotency.rs` provides the
shared digest for commands whose top-level context/reason fields follow this
contract; owners with a narrower identity define an explicit fingerprint
instead of hashing arbitrary nested payload conventions.

For live request review (reject, request-changes, hold, resume), transport
supplies the reviewed request revision and external operation key without
substituting a newer authorization snapshot. The owner checks the authenticated
platform capability or locks and matches the current owner binding before
receipt replay, then compares the original revision before any new mutation.
A former owner cannot use a previous successful review receipt to bypass
current authority. No new persistence schema is required.

Validation enqueue similarly receives the caller-reviewed revision and
explicit rejected-retry intent. It validates current management authority
under the request lock before replay. Both status projection and enqueue
derive retry eligibility from durable failure evidence and the absence of
a manual rejection event, not the newest timestamp or the rejection reason.
A manually rejected or unproven historical request is terminal; the host
must create a new request rather than retrying it.

The live final approval command is now the only writer of marketplace
approval evidence. It requires independent platform authority, a caller-reviewed
revision, effective publisher ID and (only when incomplete required stages remain) explicit override
reason/code. Under the request and owner-binding locks the owner derives the
actual publisher and stage evidence, rejects stable-identity self-approval,
and commits the approval, exact artifact evidence reference, release, receipt
and final revision together. A failed release write cannot leave a new approval.
Exact replay does not use mutable current validation stages or publisher data.

Registry release yank/unyank now consume the exact reviewed permanent
authority-witness revision, verify current release authority before replay,
and require the triggered witness to advance exactly one step. Owner transfer
uses a monotonic owner-binding revision (including A→B→A), and exact receipt
replay never reacquires or changes ownership. Migration 000344 fences owner
binding revision changes and stores reviewed revisions in all three receipt
ledgers, preserving old audit rows with unknown reviewed revision instead of
fabricating a replay identity. The release witness remains the single source
of release authority revision; no second counter is introduced.

Registry publication now persists the exact reviewed `expected_revision` with
its operation receipt and verifies it, the actor, semantic evidence, and the
same request–release–artifact identity on replay. Migration 000338 preserves
older receipt audit records with an unknown revision instead of reconstructing
it from current request state; those keys fail closed and require operator
reconciliation. New receipt writes require a positive, incrementable signed
revision, and that recorded revision is immutable. Drain old publication
writers before applying this migration. No releases or historical receipts
are deleted or rewritten.

Platform-build, Alloy and external-prebuilt staging retries keep the current
owner authorization and eligibility checks, but return the existing receipt
and locked request revision without reapplying stage effects. A new owner
command must satisfy the current revision CAS before advancing later stages.
The platform-build receipt compares both the OCI manifest and signature
manifest identities. Owner-evidence attempt numbering uses the checked
successor and rejects exhausted attempts rather than overflowing. On
2026-12-23 scoped governance/build/promotion/distribution and installation
migration smoke tests passed, including the SQLite and PostgreSQL 17.12
publication-receipt migration. This is not distributed rollout evidence.

### Private artifact object storage identity

Direct object uploads and staged upload chunks use create-only storage
writes. A generated-key collision cannot overwrite existing bytes, and a
failed/ambiguous put does not authorize compensating deletion. Cleanup after
a confirmed successful put still follows the existing owner effect protocol.
Ambiguous writes can leave orphan bytes for offline reconciliation rather
than risk deleting another owner's object.

Private-object GC takes a read-committed owner transaction, requires
the namespace root to exist, revalidates the candidate's owner, namespace
and policy identity, and checks current live object references in addition
to staging snapshot references before claiming deletion. This prevents a
premature queue row from authorizing deletion of currently referenced bytes.
The new regression test covers a deterministic generated-key collision and
an injected premature GC intent. Tests and PostgreSQL concurrency have
not been executed. This is not a permanent physical-key non-reuse ledger:
other storage paths, old keys after deletion, and interrupted private-object
deletes still require stronger fencing. Namespace data-object holds and
durable delete claims have their own mutual exclusion (see below).
Published digest-addressed CAS still has no generation-conditioned delete.

### Permanent private upload key authority

Migration m20261208_000229_reserve_private_object_keys establishes Modules-owned permanent allocation
evidence for direct object uploads and upload chunks. New keys retain the
namespace-first calendar/shard layout but use the disjoint `.object` and
`.part` suffixes. Allocate and commit before any storage put; a collision
or an uncertain allocation result never authorizes a put. Only the exact
owner transaction publishing live metadata advances reserved to published.
The allocation survives deletion, failed writes, and namespace purge.
Snapshot and restore copy intents persist both the source namespace identity
and the destination allocation. A source must still be published and
non-retired before it can be copied. Only a reserved destination may receive
bytes; a published key is never rewritten if its bytes disappear.

The one-way lifecycle is reserved, published, then retired. Snapshot collection
retires every exact snapshot-owned key in the same transaction that commits
the collecting decision, before crossing the object-store boundary. A resumed
collector verifies the retired owner-scoped identity and accepts NotFound;
it never recreates or republishes those bytes. Object GC similarly retires
the key with its durable delete claim. Database guards prohibit key deletion,
identity rewriting, state reset, and retirement reversal. Snapshot-copy intent
identity is also append-only: source/target keys, both namespace identities,
owner, operation, manifest evidence and idempotency digests cannot change or
be deleted. Its only lifecycle is intent -> staging -> committed, with a
one-time committed timestamp.

Migration 000230 adds retirement authority, binds source namespace identity
to existing copy intents, and backfills surviving legacy evidence from live
objects, idempotency receipts, upload chunks, GC candidates, snapshot rows and
copy intents. It aborts on conflicting or reused physical keys rather than
guessing. Migration 000231 makes copy-intent identity immutable and enforces
the monotonic status/timestamp lifecycle. Existing collecting snapshots are
retired during cutover. Keys with no surviving database evidence cannot be
reconstructed; old writers and collectors must be drained before migration,
and unknown orphan keys still require offline reconciliation. Reserved-only
allocations remain retained.
Namespace object migration also binds its durable per-copy intent to this ledger
(migration 000232). Source identity must be published and non-retired; target
identity must be reserved until the reference and checkpoint commit. Legacy
copy evidence is backfilled only after scope and collision preflight; drain old
writers and collectors first. New destinations use `.migration` keys. Pending
copies are not GC-authorized; replays recheck owner state before issuing a
create, and commit publishes the exact allocated key without external I/O in
its transaction. This does not revoke already-dispatched storage requests.
Published digest CAS physical-generation cutover and external in-flight writer
fencing remain pending. See [physical object identity ADR](../../../../DECISIONS/2026-12-08-module-physical-object-identity.md).
Regression sources are authored; database and storage execution are pending.

### Published CAS staging identity

Byte and file staging share one create-only write path. File staging keeps
its streaming preflight, bounds the subsequent buffered read to the
verified size plus one byte, and verifies the exact buffer before publication
to staging. Publish/discard validate the persisted staging path against the
store prefix, platform staging zone, calendar partition, UUID shard and
stage identity, independently of the current date. Inventory accepts only
the exact canonical digest-derived path. A collision or ambiguous put
does not authorize deletion. These checks do not authenticate a forged
descriptor with both a replaced identity and a matching key; callers remain
trusted internal owners of staging descriptors. They do not prevent reuse
of a previously deleted key or provide generation-conditioned deletion.

### Published CAS GC worker authority

Migration m20261208_000228 introduces a permanent per-digest revision row.
Mark and claim allocate strictly increasing signed database revisions from
this row even after candidate revocation or successful completion. The
publication reservation also locks the row before inspecting the candidate,
so candidate absence is no longer an unlocked gap. The lock order for
these operations is digest authority, candidate, reservation. Keep the
revision rows indefinitely; do not prune them with GC candidates.
Migration 000233 now enforces immutable digest identity, zero birth, exact
successor (or unchanged lock write), and rejects deletion/replacement. Mark,
claim, completion, revocation, reservation release and admission use the same
revision-before-candidate order. Candidate reads fail closed if their revision
no longer equals the permanent authority. The migration also prepares permanent CAS
generation rows with one published generation per digest and irreversible
claim-bound retirement. No generation storage path or node-agent reader is
activated by this schema migration.

The explicit ModuleControlPlane generation store now implements the byte path:
reserve a fresh stage UUID as the permanent generation under the digest fence
and exact live publication lease, commit before create-only PUT, verify the
stored digest/size, then publish under the same lease and fence. An already
active generation is verified, never rewritten; a concurrent loser remains
reserved. Reads resolve the active generation and verify actual bytes, with
no digest-path fallback. Lost or colliding keys fail closed. Legacy GC treats
active generations as protected; generation-mode digest deletion/inventory
and unstaged publication are rejected. The ordinary facade composition and
node-agent remain digest-path based until a coordinated cutover; do not mix
these modes for live admission. Reserved orphan collection requires separate
writer quiescence. Migration 000234 binds every node claim to its exact
reconciliation, node, installation, release, digest and optional physical
generation. Existing claims are backfilled as legacy, never upgraded by
inference. The controller checks that the original binding remains current
on replay, heartbeat and report; the agent reads only the issued UUID key,
verifies bytes and echoes the UUID in its report and health evidence. The
local cache remains digest-addressed. The ordinary publication composition
is not switched yet. Regression sources are authored but not executed.

Unconditional legacy digest deletion cannot revoke an in-flight request by
expiring its lease. A stalled legacy candidate remains claimed and blocks
republishing; the 300-second lease is only an operator warning threshold.
Drain/fence old workers and reconcile its physical object and durable claim
offline before clearing it. Deleted legacy candidate revisions are not
reconstructible.

Migration 000235 adds the immutable optional generation UUID to the existing
candidate ledger. Null is legacy, never inferred from revision history.
The explicit owner-composed generation store exposes
`reconcile_generation_blobs`: inventory comes from published generations and
outstanding bound candidates, not object-store listings. A legacy marked
candidate cannot transfer its grace period to a new generation. Under the
same digest fence the collector rechecks admission references, persisted
holds, publication reservations and grace, advances the claim revision, and
retires the exact generation in the claim transaction before any external
delete. A resumed worker must match the bound UUID and retired revision.
Repeated deletes of that immutable key, including NotFound, are safe; only
the exact binding/revision may complete after a separate absence read.
A delete or absence-read failure leaves that generation pending, but the
pass still processes other authorized generations and returns the first
storage error unless an authority failure stops it sooner. Old digest-only
APIs cannot claim or complete a generation-bound candidate. No reserved
orphan is authorized by this path. Production composition remains unchanged:
drain old workers, migrate verified legacy bytes and coordinate
publication/read/worker cutover. Live provider and PostgreSQL concurrency
verification remain pending.

### Legacy CAS byte preparation (not activation)

Migration 000236 records a permanent copy attempt keyed by the generation
UUID, binding the logical digest, exact size and reservation time. The
owner-composed generation store exposes `prepare_legacy_blob_generation`
for one canonical legacy digest. It verifies source bytes, locks the
per-digest authority, rejects active generations and outstanding delete
claims, and commits the attempt and reserved physical allocation before
a create-only external write. It rehashes actual target and source bytes
before recording verification. A concurrent winner is selected once per
digest; its exact physical bytes are checked before returning the receipt.
A lost or corrupt selected copy fails closed; it is never recreated at that
key. Failed/ambiguous writes and concurrent losers retain their allocations
without GC authority. A receipt cannot be reset, replaced or deleted, and
its allocation cannot be promoted by ordinary generation publication.
Both legacy source and live composition remain unchanged.

This is non-serving preparation, not a frozen inventory or writer-drain
certificate. Legacy GC can still change legacy storage; later cutover must
fence and drain old processes, reconcile all legacy claims, enumerate and
verify the complete retained/referenced inventory and prepared targets again
under the maintenance boundary, and activate readers, node claims, writers
and GC coherently. A missing prepared target requires explicit reconciliation
with a fresh identity, not automatic overwrite. No legacy cleanup or
production switch is enabled. Migration and regression sources are unrun.

### Durable storage cutover and database-side drain

Migration 000237 installs a permanent singleton owner row, initially
`legacy`/0. The trusted platform-maintenance composition
`ModuleControlPlane::artifact_storage_cutover` exposes current status,
`begin_drain(drain_id)` and `confirm_database_drained(drain_id)`.
The first command commits `draining`/1 with an immutable non-nil operation
UUID and timestamp. Admission triggers reject new publication reservations,
new GC delete claims and new node claim identities; existing claim
heartbeats/reports, GC completion and reservation release remain possible.
PostgreSQL admission transactions hold a shared cutover-row lock until commit;
the phase update conflicts with that lock and does not lock digest or node
rows. SQLite uses its serialized writer. A missing phase row is closed.

Confirmation advances exactly once to `database_drained`/2 only when all
persisted publication reservations, deleting GC candidates and active node
assignment claims are absent. Expired but persisted rows count; the command
does not reclaim claims or delete reservations. The owner expiry reaper also
checks the cutover row under the shared fence and stops deleting expired
reservations during the drain; exact release/consumption remains allowed. The same drain UUID is
required for replay, and schema guards reject reset, deletion, replacement,
skipped states and premature confirmation. PostgreSQL fails closed on
incomplete row-security visibility. No activation or freeze state exists yet.

These SQL counts cannot prove that external requests have finished or that
legacy adapters lacking a durable admission are stopped. Existing node claims
can still replay while draining; new claims cannot be issued. The irreversible
maintenance operation must not be started on a serving fleet without the
complete runbook. Old readers and production composition are unchanged;
prepared copy allocations remain non-serving. Fleet drain/fencing, external
effect settlement, complete frozen inventory, coherent activation and
legacy cleanup remain separate gates. Regression sources include SQLite
owner replay/guard checks and an opt-in PostgreSQL shared-lock race fixture;
none have been executed.

### Legacy published CAS external-effect journal

Migration 000238 adds `module_artifact_legacy_cas_effects`. The normal
`ModuleControlPlane::artifact_blob_store` and reconciler now register
every published legacy digest-key PUT/DELETE before the external call:
fresh non-nil effect UUID, kind, digest, canonical storage key, admission
revision and owner timestamp. The insert shares the permanent phase fence
with drain start. A failed insert or ambiguous commit never dispatches.
No database transaction is held across remote storage. A returned terminal
response is recorded on the exact immutable attempt, with its outcome
(success, PUT AlreadyExists/Precondition or DELETE NotFound). The adapter
retains its prior digest verification and error behavior. Unknown provider
errors, cancelled futures, lost processes or failed settlement do not
automatically retire an unresolved receipt. Neither retry, time expiry,
identity replacement nor receipt deletion can erase it.

Migration 000239 adds permanent worker-instance registrations pinned to the
legacy admission revision (zero). The owner composition allocates one UUID
on first published-key mutation; clones and adapters share that identity.
Independent compositions register distinct UUIDs. Registration commits
before effect admission; the database checks the current cutover revision,
phase and registered worker tuple under the same fence as drain start.
No writer refreshes its epoch from SQL. A duplicate or ambiguous worker
registration is not authority to adopt another row; a failed registration
never dispatches. Once admitted, the original composition can settle its
exact worker-bound receipt during drain without acquiring a new admission.
Pre-000239 receipts retain NULL worker attribution; unresolved historical
receipts continue to block drain and cannot be relabeled. Registration is
lazy and identifies owner compositions, not a complete process/fleet census
or credential; worker shutdown and external quiescence remain separate gates.

Migration 000240 introduces an immutable, per-effect reconciliation receipt
during the exact drain. The trusted maintenance authority must independently
establish that the original dispatch cannot start or produce any further
external effects, including delayed provider retries. It attests either
never dispatched or terminal with no further effects, retaining an external
effect-specific evidence package identified by a unique UUID and SHA-256,
and supplies its attestor UUID. The owner checks the exact immutable effect
tuple (including nullable historical worker attribution and epoch), drain
and evidence identity. It serializes with the original terminal return:
cutover row first, then effect row; only one settlement path can win.
Exact replay returns the original receipt, including after database-drained;
changed evidence, reuse for another effect, and deletion are rejected.
Reconciliation never fabricates a worker response or changes returned_at.
The unresolved set excludes separately reconciled effects; ordinary SQL
reservations and claims still need independent settlement. Inventory uses a
bounded live UUID keyset query.

This is an offline trusted-attestation contract, not an automated provider
verifier, authenticated external attestation transport, or proof of fleet
shutdown. The caller must retain and authenticate the package out of band;
the UUID and digest alone do not prove quiescence. No TTL, HEAD, successful
retry or arbitrary worker assertion is sufficient. Historical unattributed
effects require proof covering all possible original dispatchers. No
production caller, credential fencing or FROZEN transition is introduced.
SQLite and PostgreSQL regression sources are authored, not executed.

Migration 000241 adds permanent, drain-bound shutdown acknowledgements
for registered owner compositions. The shared local admission gate is held
by every in-flight permit from before registration until the permit drops.
Only the originating composition may close its gate and self-acknowledge
its registered worker UUID and epoch; clones share the gate, and an ambiguous
registration cannot be adopted. A held permit blocks acknowledgement even
if the effect was externally reconciled. A dropped or cancelled permit does
not settle SQL; the database additionally requires every effect attributed
to that worker to have terminal or reconciliation evidence. The cutover
row is locked before checking the immutable worker registration and effect
set. Shutdown receipts are permanent and exact replay returns the original
timestamp. Ordinary host shutdown closes the local gate without minting
cutover evidence; after a matching drain, the server maintenance loop
attempts acknowledgement only once it has ceased accepting work and
awaited its current pass. Errors leave the durable worker unacknowledged.

Status exposes registered and unacknowledged worker counts independently
of database-drained admission status; bounded keyset inventory enumerates
unacknowledged identities. Database-drained may precede acknowledgement.
These are local published-key adapter shutdown facts, not authenticated
process exit, credential revocation or provider quiescence. Earlier
normal restarts, crashes, abandoned or ambiguous compositions, and
other host composition shutdown paths still need externally established
evidence. The separate trusted offline `attest_legacy_worker_shutdown`
command records the exact registered identity and drain with unique
evidence UUID/digest and attestor UUID. Local and external sources are
mutually exclusive, immutable, and serialized on the worker row.
The offline caller must authenticate and retain its evidence package;
the API cannot independently prove process termination. No automatic
recovery acknowledgement or production verifier is introduced. Staging,
generation and direct storage operations are not covered. FROZEN remains
unavailable. SQLite and PostgreSQL regression sources are authored, unrun.

Migration 000242 introduces a permanent, drain-bound legacy credential
fencing plan and separate external attestation receipt. A trusted offline
maintenance authority must declare an immutable manifest of every physical
storage target, all principals, the worker/principal mapping (including
shared credentials and unknown historical dispatchers), credential issuance
and refresh paths, presigned URLs and direct filesystem access paths. The
fixed scope is `module-artifact/objects/platform/sha256/` on every target.
The manifest must cover denial of all mutation paths in that namespace
(including versions, multipart completion, copy, lifecycle and replication)
and generation-writer isolation. Record only non-secret UUIDs and the
manifest SHA-256; retain the authenticated evidence package externally.
The subsequent attestation binds the exact plan, drain, unique evidence
UUID/digest and attestor UUID. A declaration, rotation request, expiry,
policy upload, or worker acknowledgement is not proof of enforcement.
Both commands serialize on the permanent cutover row and are exact-replay
only. A changed or incomplete manifest cannot be silently replaced: stop
the cutover and resolve the deployment discrepancy before proceeding.
PostgreSQL and SQLite reject direct mutation, deletion or replacement
of the plan or receipt. Status distinguishes plan and attestation from
the worker count and SQL drain; receipt existence does not clear effects.

The existing StorageRuntime shares an object_store client and possibly
ambient S3 credentials, or local filesystem permissions. Its worker UUID
is not a provider credential identity; issuing fictitious per-worker
revocation receipts would be unsafe. Real IAM/OS policy enforcement,
credential rotation and prevention of reissuance, provider-specific
verification, and complete target/principal inventory are still deployment
responsibilities. No provider administration client, authenticated attestation
transport or automatic verifier is wired into the serving runtime. The
external quiescence verifier must independently check the exact package,
actual current provider fence, generation separation and outstanding
provider-side requests; a fence receipt alone is not FROZEN authority.
No universal staging/generation write fence is claimed. Regression sources authored,
not executed.

The AWS S3 operator tool implements concrete provider-side policy
application for conventional commercial AWS general-purpose buckets:
an unconditional deny of legacy published-object non-read actions, a
generation mutation deny except for exact dedicated same-account IAM role
ARNs and a separate deny unless the immutable IAM RoleId matches the
reviewed role session identity, plus bucket-wide denial of lifecycle,
replication and ownership-control reconfiguration. Plan v2 binds the
GetRole identity and trust policy and rechecks both around application and
inspection. Recreated roles with the same ARN do not inherit mutation
access through this exception. Existing v1 plans require fresh review;
installed v1 policies can be strengthened without removing their Denies. It grants no privileges. Existing lifecycle or replication
configuration blocks application, and BucketOwnerEnforced is mandatory.
The tool preserves existing statements, binds the plan to the drain and
manifest digest, checks expected bucket owner and region, requires explicit
exclusive policy administration and reviewed plan digest, then re-reads
the resulting policy and preconditions. There is no atomic provider CAS for
bucket policy writes. Role identity/trust observations do not prevent
assumption of an admitted role, later IAM policy changes or credential
issuance. AWS root/policy administrators, actual effective permissions,
already accepted requests, scheduled work and other targets remain
separate evidence requirements. The tool is never called by the
serving host and emits a policy observation, not a complete fence receipt.

Migration 000301 adds a drain/plan-bound permanent storage principal
registry and append-only retirement facts. Registration is a trusted offline
declaration, not provider admission. The identity commitment must hash a
canonical provider/issuer/immutable subject tuple, independent of target,
purpose, mutable name and policy; the authenticated external manifest
retains that tuple and encoding. SQL reserves UUID and identity digest
globally and cannot reclassify a registered legacy identity or erase its
retirement. Commands serialize on the existing cutover row and accept exact
replay only. Read the joined current record rather than treating an old
registration receipt as active authority. The registry does not authenticate
the external identity commitment, establish a complete census or issue or
revoke provider credentials. Credential issuance admission, authenticated
manifest ingestion and independent effective permission verification remain
open. Existing 000242 attestations are not upgraded into registry facts.
No serving path or FROZEN transition is enabled. SQLite regression source
authored, not executed.

Migration 000302 adds a non-serving, permanent credential issuance
reservation and independent no-live-credential settlement journal.
Reservations require the current database-drained phase, exact attested
fence plan and a registered non-retired generation principal. Only one
unsettled reservation per principal is allowed; an issuance UUID is never
reissued, even after settlement. A lost response must be recovered by
reading the exact record, not replaying the reservation. Retirement remains
immediate and prevents all new reservations; existing unresolved
reservations remain visible and may be settled after retirement.
Settlement requires a distinct evidence commitment and an attestor identity
different from the recorded issuer. It must attest that the original
dispatcher can no longer issue and all credentials from the exact request
are ineffective. UUID inequality does not authenticate independence.
The cutover row serializes reservations, settlements and retirements;
SQL guards forbid mutation/replacement of history, including SQLite
implicit rowid replacement of principal registrations and retirements.
No provider dispatcher, authenticated credential broker, automatic expiry
settlement, production activation or FROZEN transition is implemented.
A reservation receipt is not a transferable dispatch permit or authorization
to call a provider. Actual dispatch fencing and crash reconciliation require
a broker controlling every issuance/reissuance path and independent live
evidence. SQLite regression source authored, not executed.

Migration 000303 adds the owner maintenance broker dispatch boundary.
The broker creates a fresh reservation, rechecks exact request and
non-retired generation principal, commits an immutable one-shot dispatch
marker and only then calls the deployment-selected provider port. A
private non-clone permit cannot be reconstructed from a receipt. No
database transaction spans external I/O. The adapter must independently
verify the immutable identity and exact reviewed request commitment,
perform one call without hidden retries or detached work, and return no
secret-bearing errors. The local call is bounded to 30 seconds; timeout
or cancellation is not proof of no provider effect.
A second cutover-fenced transaction records the local return observation
and admits a successful response only if the principal remains admitted
and no settlement exists. If retirement wins before dispatch admission,
no provider call starts; if it wins before response admission, the
response is discarded. An already-admitted dispatch can still reach
the provider after retirement; provider-side enforcement and independent
settlement remain mandatory. No observation releases the unresolved
issuance hold, including a successful response. Failure, cancellation,
or an uncertain commit cannot authorize retry. The broker port is
executable with a supplied trusted adapter, but no AWS/OS provider
adapter, authenticated maintenance composition, serving activation or
FROZEN transition is wired. SQLite regression sources authored, unrun.

The AWS-only offline broker adapter now implements a concrete STS
AssumeRole path without adding SDK dependencies. It accepts a
deployment-pinned CLI v2 executable and an explicit temporary bootstrap
session of a distinct same-account issuer role. No ambient profiles,
IMDS or credential_process fallback is used. It checks GetCallerIdentity
against the reviewed issuer RoleId, reads the exact target RoleId and
trust policy immediately before AssumeRole, checks the returned
AssumedRoleId and session ARN against the issuance UUID, and rereads the
role before admitting the response. A recreated role, drift, timeout
or mismatched response remains an unresolved effect, not retry authority.
The immutable AWS principal commitment is SHA-256 of compact JSON
[`"rustok.storage.principal.aws-role.v1"`, `"aws"`, account, RoleId].
The separate request commitment binds operation IDs, both identities,
exact role ARN, reviewed trust digest, bucket, region, fixed generation
prefix, 900-second lifetime and canonical session policy. The policy
allows only GetObject/PutObject/DeleteObject on that prefix and explicitly
denies other actions and those actions on other resources or buckets
outside the reviewed same-account owner (`s3:ResourceAccount`). AWS
GetCallerIdentity is an exception to ordinary permission evaluation.
The private adapter is reached through the owner broker; it makes a
single AssumeRole call with AWS_MAX_ATTEMPTS=1, bounded output and
redacted errors. No raw credentials are persisted or exposed in Debug.
This intentionally does not implement listing, multipart-specific
operations or automatic refresh. The trusted OS deployment must isolate
the CLI installation, child environment and secret material. Binary hash
readback is not an immutable executable handle.
The request digest does not authenticate manifest membership or prove
that role trust, bucket ownership, administration and effective
permissions remain unchanged; a provider-side trust/enforcement
boundary and independent verification are still mandatory. No IAM policy
is changed, no storage client is activated, no FROZEN transition is
introduced. Offline regression sources authored, not executed.

The generation owner additionally exposes an explicit separated-client
composition: legacy reads and staging use the first client, while
generation publication, copy-target verification, reads and GC use the
second with no legacy fallback. Same-handle or mixed-kind composition is
rejected by that entrypoint. Different clients are not proof of distinct
IAM credentials or correct physical placement; deployment must establish
those facts. The same-client constructor remains for isolated verification
and compatibility, not a credential-fenced cutover. No live serving switch
or credential issuance is introduced. AWS tool and Rust regression sources
are authored, not executed. Other S3-compatible providers and local
filesystems still need provider-specific enforcement.

See [AWS S3 operator procedure](../../../utils/rustok-storage/scripts/README.md#aws-s3-cas-credential-fence-maintenance-only).

Database-drained confirmation and status now also account for the unresolved
effect set. A previously admitted effect may return during drain, but a
new physical PUT/DELETE is denied even when the caller holds an existing
SQL reservation or deleting claim. Such undispatched work requires explicit
maintenance settlement. This is intentionally conservative: no generic
operator command to clear uncertain effects is introduced. SQL records an
observed response, not proof that all underlying provider requests finished.

The node agent uses `StorageArtifactBlobStore::for_assignment_reads`,
which rejects all adapter mutation methods. The owner journal covers
published legacy digest keys only, not staging or generation objects.
Unbound low-level storage constructors are retained for isolated composition
and tests; they are not owner-fenced. Do not use them for production legacy
mutation. Deployment must fence old binaries, storage credentials and other
direct provider clients, establish external worker and provider quiescence,
and explicitly reconcile unresolved effects before allowing a frozen
inventory. Neither migration nor compilation/regression execution is certified.

### Durable CAS retention/collection admission

Migration m20261208_000227 makes a durable published-blob delete claim and
a persisted hold protecting the same CAS digest mutually exclusive. The
database guards use serialized target facts, including both referrer and
subject digests. PostgreSQL uses a shared nonblocking transaction gate and
requires read committed; SQLite uses its serialized writer. The gate is
global (brief cross-digest contention is possible); a busy transaction
must retry, never wait on a new lock while holding an unrelated owner row.
The GC store checks persisted holds at mark, claim and completion; the
claim trigger closes the race with a concurrent hold insert or update.
An elapsed hold conservatively protects physical bytes until reaped.
A new hold is rejected while a durable deleting claim exists, not silently
accepted after external deletion has been authorized. Drain old collectors
and hold writers before applying the migration. Existing hold/claim conflicts
block the migration and require offline storage reconciliation.

This protects published-blob GC claims, not all GC adapters or independent
data-object storage. A hold is not proof of byte existence after a claim
has completed. The external store still lacks a generation-conditioned
delete; automatic reclaim is now disabled as described above, pending
a storage-authority protocol that can safely resume interrupted claims.
Regression tests are authored, not executed; PostgreSQL concurrency
and migration execution remain unverified.

### Irreversible checkpoint under watchdog preemption

The coordinator uses one positive, at-most-seven-day observation duration
bound with service admission and installation activation. It derives the
deadline with checked arithmetic and refuses a revision advance outside the
positive database range before mutating the checkpoint. This is not evidence
that the underlying rollout has converged. All six coordinator unit tests
passed locally with Rust 1.100.1 on 2026-12-23.

A transition past the point of no return remains visible and forward-only.
The watchdog preserves its checkpoint revision, reason, and fences rather
than moving it to ordinary intervention, which can permit explicit
predecessor recovery. The owner also rejects a second point-of-no-return
commit or generic intervention on that checkpoint. This does not bypass a
stale epoch for finalization or repair previously rewritten checkpoints.

### Reviewed transition rollback revision

The transition rollback command rechecks the reviewed checkpoint revision
under the installation serving fence before selecting the retained predecessor.
A governed checkpoint must be observing or awaiting intervention. Its rollback
receipt and immutable recovered checkpoint are written in one transaction;
the recovered revision is exactly the reviewed revision plus one, and same-key
replay checks this identity without consulting current serving selection.
Ungoverned activation receipts have no checkpoint and are only accepted by the
owner with an absent expected checkpoint revision; operator transports always
require a positive revision.

### Direct rollback predecessor uninstall fence

Uninstall cannot retire an inactive installation while an active release in
the same scope points to it as its exact direct predecessor. The check is
made under the shared platform/tenant serving fence, independently of any
timed rollout hold, and precedes the uninstall receipt, revision, work
retirement and outbox writes. This is intentionally conservative: even when
rollback is currently prohibited by migration or authorization policy, an
active successor retains its predecessor until it stops serving or the
lineage changes. Ordinary inactive installations remain removable subject to
other lifecycle guards. Existing active references keep the retained payload
eligible for preservation by the CAS reference check. Deactivation and
uninstall now re-read their receipt and current admission under the fence.
This does not repair previously uninstalled predecessors, protect direct SQL
writers that bypass the owner, or fence independently created retention holds
against an already committed external GC delete claim. The latter requires a
separate durable hold/collection admission protocol. Regression assertions
are authored but not executed; PostgreSQL concurrency remains unverified.

### Artifact lifecycle command replay

Activation, deactivation, direct/transition rollback and uninstall bind the
durable receipt to the authenticated actor as well as the existing scope and
operation preconditions. A different actor cannot replay the receipt by
reusing its key. Trace, correlation and free-text reason remain audit data.
Activation discovers only the scoped installation slug before acquiring
the serving fence, then checks the receipt again before loading mutable
admission facts. Exact retries return the original result without another
event. No schema or receipt backfill.
The static lifecycle journal applies that actor binding to all operation
replays, including direct executor and post-hook recovery/compensation paths
and retries after a concurrent unique-key conflict. A historical row without
recorded actor evidence cannot replay as a newly authenticated actor. Trace,
correlation and previously derived effective state remain non-semantic.

### Tenant artifact inventory and serving approval

The tenant inventory is a bounded, authorization-fenced projection of exact
retained tenant installations, excluding uninstalled or inactive platform records. Active inherited Optional
platform installations appear with tenant intent only, not installation-scope
write authority. It exposes exact identities, manifest and payload digest,
admission and registration state, intent and installation CAS revisions,
predecessor identity and grant revision for review. A result
over the completeness bound is rejected rather than truncated. Neither
inventory nor an active selection proves observed runtime readiness.

The authorized tenant serving entry points require current direct-session
operator authority in the owner transaction and the host's current exact
release approval for the selected installation and its full locked closure.
Verification policy revisions and the persisted sandbox policy must match the
deployment approval. Governed activation checks this authority before staging
and again before selection; rollback does the same for the retained target.
Exact authenticated receipt retries do not need fresh deployment approval.
Authenticated intent, deactivation and inactive uninstall use the same
current operator fence. A newly effective fallback or explicit enable of an
effective provider must also pass current exact root and dependency approval
with the execution owner's tenant-effective sandbox policy. Reducing exposure
without selecting another provider needs no deployment approval. The host adapter denies platform fallback by default and accepts only explicit
tenant/release opt-in with current policy and tenant-effective sandbox grants.
That approval does not admit or mutate platform-scope installations.
Finalization locks current direct-session/RBAC authority before convergence
and hold release and checks the credential deadline before commit and replay. Multi-replica PostgreSQL and mounted
runtime acceptance remain tracked in the [implementation plan](./implementation-plan.md).

### Transition-scoped rollback identity

Transition rollback resolves the activation and current authorization terms
inside one RLS-scoped transaction under the serving fence. It requires the
latest activation by installation revision, rejects an activation superseded
by a later recovery, and stores the requested activation operation identity
in the rollback receipt. Exact retries read that receipt before mutable
status checks; another activation ID or direct-command retry conflicts.
Migration m20261208_000226 preserves existing receipts without guessing their
original activation ID. Legacy direct receipts retain direct replay; old
transition requests with unbound receipts fail closed and require operator
reconciliation. Drain old writers before migration/cutover. Regression
execution and PostgreSQL concurrency verification remain pending.

### Immutable descriptor identity in lifecycle admission

The owner applies the shared artifact descriptor identity validator to the
activation candidate and then-serving predecessor, rollback target, tenant
intent snapshot and mutation, permission-registration recovery, and
active-dependent scan before new selection, intent or permission effects.
A structurally valid descriptor must also
match the persisted slug, version, installation payload digest and admission
payload digest. Corruption in the dependent scan cannot prove the absence of
a dependency. Failed transactions do not advance selection, change intent or
consume their command keys; exact committed lifecycle receipt replay remains
separate from new eligibility checks. In the post-fetch admission replay
race, the fetched reference and descriptor must agree with the committed
installation before reusing the receipt for RBAC registration. The pre-fetch
replay still uses the stored descriptor and performs no registry I/O.
This is structural identity validation, not a
replacement for registry trust, grant continuity, or dependency-topology
admission. Owner regressions cover SQLite activation, rollback, tenant
intent, deactivation, pending permission replay and concurrent conflicting
provider responses. The three focused owner regressions passed locally with
Rust 1.100.1 on 2026-12-23. The full installation unit-test subset then
passed (34 passed, one PostgreSQL test ignored); its serving-closure fixture
now supplies the descriptor payload digest rather than the OCI manifest digest.
PostgreSQL runtime verification remains separate.

The database-only native drain scenarios acquire a separate exclusively owned
PostgreSQL database per scenario through the shared test fixture supervisor.
Schema-local cases retain a registered one-session search_path, while the
active-worker case retains the public journal. The dev dependency explicitly
disables the test transport fallback; no owner transaction evidence relies
on a mock transport. Scoped CI selects the maintenance-window and active-worker
cases with a disposable database, not stock CLI/native binaries. Stock
successor boot and rollback rehearsal now acquire an exclusive group of one,
two or three independent stores. Direct keyring, baseline, successor,
wrong-database negative, archive/restore, controller and rehearsal/restart
processes are registered; EOF and direct PID/exit evidence remain explicit.
Every stock CLI call uses bounded output on the registered direct process.
The predecessor and successor agent subprocesses require successful exit
and explicit owner drain evidence; the recovery fault case separately
checks the expected failed exit, exact booted PID absence and closed listener.
An opaque obligation retains the entire group on uncertain native-agent
settlement. Compatible rehearsal defaults to the Content composition;
the incompatible Channel journal case defaults to Digital Case. Native
stock binaries and mTLS/runtime acceptance remain separate owner evidence,
not implied by the database-only test results.
The native drain tests use a fixture-local current-thread runtime with a
16 MiB stack and a boxed gate future, including the SQLite and database-only
variants. The test thread is joined and panics are propagated; no production
stack settings or CI-wide environment override are involved.

The stock native-rollout test fixtures use a single narrowly justified stdout
sink for their 17 existing `PASS:` evidence markers. Fixture bridge shutdown
asserts cancellation rather than discarding the join result; expected
connection closure errors are explicitly logged. These test-only changes
preserve the evidence protocol and are not a claim that the opt-in native
rollout/Recovery process scenarios have been executed locally.

### Artifact rollback admission

The direct rollback command discovers the scoped immutable slug, acquires
the serving fences, then rechecks its durable receipt and current source
admission, predecessor and migration evidence. The target capability-grant
revision supplied by the caller is a positive expected revision, not a
grant update: a mismatch is rejected and rollback never rewrites the
installation grant revision or sandbox policy. The selected predecessor
descriptor must match the fenced slug and its persisted immutable release
identity. These checks do not replace the
RBAC-owner grant continuity/epoch gate or the complete governed recovery
protocol. The extended owner regression is authored, not run; concurrent
PostgreSQL replay and rollback ordering remain unverified.

### Artifact tenant lifecycle admission

Tenant enable/disable discovers the scoped immutable installation slug before
acquiring the platform and tenant lifecycle fences. Under those fences it
rechecks the durable operation receipt, then current installation eligibility
(including absence of uninstall evidence) and complete persisted descriptor
identity. The intent snapshot uses the same validator. A delayed
command cannot recreate tenant intent after a concurrent uninstall commits.
A concurrent exact retry that reaches the fenced receipt check returns the
original committed revision without another event or revision increment, only
for its original actor under current operator authority. The inherited
snapshot has revision zero and synthetic expected revision one; a new first
explicit write commits revision two, consuming that precondition. Historical
revision-one rows and receipts are retained without rewriting.
The shared installation lifecycle command validator rejects a revision at
the signed database maximum: every mutating command must have room for a
representable successor. Boundary regression assertions are authored, not
run; PostgreSQL concurrent replay and uninstall ordering remain to be tested.

### Static settings boundary

`rustok-modules` owns static tenant settings persistence, revision/CAS,
idempotency, localization rows, and lifecycle serialization. The declaring
module owns field semantics and runtime consumption. `tenant_modules` and
`module_static_tenant_lifecycle` are private owner persistence; consumers must
use owner read/policy ports rather than query those rows directly. A successful
static settings mutation writes `TenantUpdated` through the configured Events
writer in the same owner transaction as the settings, revision, and replay
receipt. Publication failure aborts the mutation.

The lifecycle writer returns one browser-safe settings snapshot for a
specific static module, as well as the bounded collection of explicit
overrides. Both read the settings and revision in one database snapshot.
The exact read exposes inherited state at revision zero when there is no
override or lifecycle aggregate. Reading it does not materialize settings.

For static normalized, exact-locale and source-locale settings writes, a database
error while claiming the aggregate leaves the admitted receipt processing rather
than recording a terminal failure. A failed rollback does not trigger claim
release or receipt finalization; failed claim cleanup also retains the receipt.
Retryable static normalized settings errors and database errors in locale writes
keep the request fingerprint in processing state even after confirmed cleanup;
the same request must wait for receipt lease expiry before retrying. The shared
receipt implementation can reclaim processing after five minutes, including
uncertain cases; retaining the receipt is not a durable reconciliation fence,
and same-key overlap after expiry still needs owner-specific recovery. A receipt
token alone cannot safely replace the aggregate key without atomic admission,
claim/reclaim and handling of existing claims. The new failure-path tests remain
unrun.

SQLite reads use the tenant owner's `tenant_identity_keys` projection in the
same statement as the module rows. The tenant migration must be applied before
these reads; an unavailable projection fails the read rather than falling back
to an unverified tenant identity. Static lifecycle and override mutations
resolve the parent's stored key in the mutation statement and reject conflicting
or orphaned identities. The watchdog resolves either valid representation inside
its claim transaction. Operation lookup by ID and the remaining cutover and
host-level verification are documented in the implementation plan.

The SQLite journal migration adds normalized uniqueness for tenant and
idempotency UUIDs across BLOB and canonical text representations. Existing collisions
prevent migration and require operator reconciliation; neither receipt is
silently selected or discarded.
Journal admission, idempotency lookup, and the tenant-scoped failure list
validate the owner identity projection within each statement. Admission stores
the parent's exact SQLite key, so a valid text parent remains compatible with
the foreign key. The reaper revalidates each operation ID and its tenant inside
its transaction before updating a journal or releasing a claim. Direct journal
status, discard, recovery and result-snapshot statements now check operation-ID
uniqueness, supported operation/key encodings and tenant owner identity in the
same SQLite statement. This is an identity-consistency fence, not caller
access authorization. Unsupported operation-ID and idempotency-key legacy
encodings require explicit reconciliation. SQLite SQL models, including a
two-connection stale-read scenario, passed; the new Rust regressions have not
been run.

Current writes normalize against the active host-resolved manifest schema, and
disable retains settings. The server supplies the active schema to the owner
for ordinary enables and enable-direction compensation; the owner validates
retained settings under the lifecycle claim and commits normalized settings
with the intent and revision. Dormant settings can be repaired while disabled
via `update_static_normalized_settings`. The CLI and server installers supply
[compiled settings schemas](../../rustok-distribution/src/static_settings.rs)
for seed enablement. Static rows do not yet
persist the exact schema digest plus `not_applicable`/`ready`/`migration_required`
columns. The server manifest adapter rejects an unknown module or missing package
manifest rather than treating it as an empty schema. The package schema still
needs exact active-release evidence through the owner schema-evidence cutover.
Both static settings write paths now reject a detected unresolved
tenant or platform transition with a predecessor, rather than substituting the
candidate schema for missing predecessor evidence. This conservative read is
not atomic with transition creation and does not cover static distribution
rollout state, so N/N+1 write safety is not yet established. Lifecycle toggles,
compensation, and post-hook retry also reject detected unresolved tenant or platform transitions
after replay and claim; the read is not an atomic transition fence.
The reviewed settings CAS currently compares recorded intent and platform
default, not the complete effective policy with dependencies, quarantine,
maintenance, and runtime availability. It must not be used as evidence that
the reviewed effective-policy snapshot is unchanged.
New post-hook retry and compensation are disabled: the settings digest and
selected-intent evidence do not establish the original executable/installation
identity or prove external work stopped. Plans report `retryable = false` and
recommend no automated action; existing committed retry receipts can be replayed
without dispatch. The public executor also rejects new source-bound compensation
commands. This includes legacy operations whose aggregate claim is already
absent. No proof-based reconciliation procedure is implemented. Ordinary new
toggles and old writers are not yet comprehensively fenced from every legacy
uncertain operation. See the server lifecycle incident runbook. The new Rust
regressions, including the ignored PostgreSQL test, have not been executed.

The canonical current/target contract and gap table are in
[Settings and Configuration Architecture](../../../../docs/architecture/settings.md),
governed by the
[platform and module settings ADR](../../../../DECISIONS/2026-09-22-platform-module-settings-architecture.md).

## Migration assessment boundary

`MigrationPreflightInput` and `MigrationPreflightReceipt` carry the canonical
`rustok_core::MigrationSafetyAssessment`, not an independent safety boolean and
optional reasons. Maintenance/unknown facts deny automatic mode even without
reason text; missing settings protection, irreversible effects and
cross-revision copies also deny it. The receipt's `is_automatic_eligible()` is
the shared consumer predicate used by governed transitions, the coordinator and
data-upgrade evaluation. The coordinator rejects a foreign operation/module
receipt before creating a checkpoint. Receipt bodies are not persisted in those
checkpoints; incomplete wire bodies fail decoding rather than reconstructing
safe facts from old flags.

The [assessment ADR](../../../../DECISIONS/2026-11-05-migration-safety-assessment.md)
does not complete native execution or consolidation admission. Dynamic
descriptor facts and SQL-operation summaries retain their different evidence
scope. Production authorization remains owner-derived.

## Integration

Rhai and WebAssembly artifact descriptors select executors from
`rustok-sandbox`. A package preserves both its OCI manifest digest and its
verified payload-layer digest. Alloy drafts carry source lineage and create
immutable module releases/packages. The server supplies infrastructure adapters
and mounts owner transports.

For an Alloy marketplace fork, the owner can materialize one exact active Rhai
workspace only after validating its publication projection, admitted workspace
media type, source digest, and canonical verified CAS bytes. This neutral
owner contract does not depend on Alloy or expose catalog DTOs or mutable OCI
references as executable source.

Host command and HTTP adapters dispatch admitted artifact bindings through
`ArtifactCommandBindingRequest` and `ArtifactHttpBindingRequest`. These
envelopes keep the immutable release, admitted binding set, installation target,
tenant, payload, and authenticated execution context together at the owner
boundary instead of spreading one operation across positional arguments.

`ControlPlaneInfrastructure` is the owner context for clock and UUID ports.
`ModuleControlPlane` creates one production context and can accept an injected
context for deterministic owner fixtures. Admission, installation lifecycle,
build, release, publication, binding-idempotency, event/schedule delivery, and
identity-allocating object-data operations use it for installation, operation,
outbox, verification, commit-evidence, governance aggregate, validation-stage,
claim, event, delivery, work-lease, upload-session, private-storage,
GC-candidate, export, secret-event, lifecycle-correlation, CAS-stage,
OCI-temporary-stage, static-promotion operation, and lease-time identities.
Schedule materialization also
uses the injected owner time. Direct system clock and random UUID access is
confined to the default infrastructure adapters outside test fixtures.
Database-expression timestamps remain owned by the transactional storage
adapter so one commit uses the database clock.

Effective availability is returned as `ModuleEffectivePolicy`, not reconstructed
by a host from a boolean set. Its `sha256:` policy revision covers the exact
ordered definition catalog, normalized platform defaults, and persisted tenant
overrides plus owner-resolved artifact runtime evidence. Each selected artifact
must resolve an exact active installation through tenant RLS, a matching durable
capability-policy revision, an affirmative executor-availability input, and an
enabled dependency closure. This input is not necessarily a health probe. The
policy retains only redacted installation/revision facts,
not grant contents or resolver failures. A channel owner can add a canonical
tenant-safe snapshot containing channel identity, surface, binding state, and
its own `sha256:` revision. The modules owner evaluates that snapshot without
resolving channel tables, and channel facts become part of the same policy
revision. Operational owners can additionally supply a revisioned maintenance
snapshot with a bounded reason code and global or module-scoped impact;
maintenance blocks serving without changing tenant enablement. Lifecycle writes and server guards
obtain the enabled projection from this same decision object; unknown modules
and unavailable artifact runtime state are explicitly denied instead of
appearing as absent implementation details.
Deserializing a full `ModuleEffectivePolicy` revalidates its digest revision,
decision keys and revision bindings, enabled/denied consistency, denial
explanations, and exact agreement between enabled modules and enabled
decisions; catalog membership and revision provenance still require the policy
owner or an exact current cache identity.

The policy revision identifies durable intent and durable runtime evidence.
It deliberately excludes the volatile executor-liveness flag: decisions still
factor executor availability in, so two policies sharing one revision can
differ in the enabled set while workers flap. That is an accepted trade, not
an oversight — churning the durable revision on every worker flap would
invalidate every revision-keyed cache and transition consumer cluster-wide.
A cached decision can lag both recovery and loss; a revision match does not
prove current executor availability. Dispatch checks do not protect earlier
authorization consumers such as server guards and RBAC. The static server
policy path deliberately remains independent of sandbox availability. Artifact
HTTP/command/UI/audit admission and non-lifecycle execution now share the
uncached mixed-catalog owner policy. It combines compiled definitions and the
bounded RLS-scoped active artifact selection, never overriding a native slug,
and treats active tenant-enabled installations as dynamic activation intent
while honoring explicit tenant override denials. The actual composed executor's
payload-kind support supplies the availability input; it is not a worker
health probe. Exact durable node readiness is still required for the resulting
deployment readiness revision, independently derived from the deployment intent,
topology digest and frozen owner assignment identities. Tenant effective-policy
revision remains independently bound to execution admission; see the
[deployment readiness authority ADR](../../../../DECISIONS/2026-11-27-artifact-deployment-readiness-authority.md). Readiness now covers the root and every selected artifact in its dependency
and co-requisite closure. Each dependency lock node must match the selected
artifact version, payload and manifest digest, and dependency edges; a native
definition without immutable artifact evidence cannot satisfy a lock node.
The owner graph validator rejects malformed module slugs, semantic versions
and payload/manifest digests, even when the supplied graph digest matches.
Graph revisions must fit the positive signed integer persisted range.
The installation root may not appear in its own transitive lock graph;
installation decoding uses the same validator as admission and execution.
These structural checks do not replace current catalog trust/admission
evidence. The host-only published review derives the immutable OCI location
from the canonical active contract and pinned platform admission, not the
registry ID or a caller-supplied reference. Listed roots require an exact
review even with no dependencies; reviewed listed dependencies bind the same
contract. The commit revalidates the host, manifest, descriptor, payload and
media type under the owner fences. The uploaded source checksum of a
platform-built release is not its executable payload identity; both security
and registry authority use the published runtime digest. The owner review
and authorized installer factory are wired into the tenant server REST
preview/confirm. That host requires an exact deployment-approved release
policy and OCI host allowlist, denies reserved native roots and dependencies,
and binds current direct-session/RBAC authority into the owner transaction
and receipt recovery. Both host Admin Marketplace tabs consume the shared
browser-safe REST contract, freeze the exact reviewed confirmation and retry
the same UUID for uncertain outcomes or pending permission registration.
A separate tenant-independent REST preview/confirm is mounted on application
hosts for authenticated host-manage operators, with explicit platform-only
deployment release approval and exact actor/scope authorization through the
owner transaction and receipt recovery. It cannot activate the provider;
tenant-only Admins do not acquire host credentials. A separate governed
platform lifecycle uses current request-bound Host Manage and exact serving
approval, complete scoped owner visibility, preserved tenant disable intent,
and smoke on every applicable declared executor pool. It exposes no bare
activation or arbitrary rollback selector. Host platform inventory and exact
checkpoint reads are not observed runtime evidence. Private registry initial
admission uses the existing ArtifactRegistry port through a separate mTLS
pull-only worker; exact reviewed references and independently verified local
payload staging remain owner input. The worker is the only credential
consumer, and no private error falls back to an anonymous client. Application
admission owns temporary files across verification, CAS, and cancellation.
The opt-in [signed admission rehearsal](../../../../scripts/verify/run-signed-private-admission-fixture.py)
uses authenticated HTTPS Distribution, actual Cosign, distinct mTLS workers
and migrated PostgreSQL with durable CAS/RBAC/outbox; it demonstrates one
inactive admission, fail-closed rejected evidence and exact replay after
worker loss. The test-support-only catalog fixture seeds published read
facts, not governance publication. Production provider IAM/KMS signing,
Marketplace transparency with real public-log evidence and fleet rollout
remain pending. The verifier routes independent trust policies by exact
repository, without trying another route when evidence is denied.
Every required artifact must match the policy's installation/graph/capability
facts and active observed assignment on the same node and reconciliation
revision. The owner checks the observed-head revision before and after the
closure read, not an atomic execution lease. Storage failures remain
infrastructure errors; unavailable or stale readiness is a policy denial.
The singleton ledger now carries a deployment-scoped revision rather than a
tenant policy digest. Its owner reconstructs the digest from stored intent,
topology and exact assignments, requires desired/observed equality, and rejects
legacy rows whose deployment intent is NULL. The tenant-specific policy is still
required and the sandbox compares its admission revision separately. Fresh
reconciliation is mandatory at cutover; historical observations are not promoted.
Contextual channel/maintenance owner inputs,
the reconciliation producer's full revision parity and atomic runtime fences
remain outstanding.
The active installation resolver chooses the effective tenant/platform scope by
slug before checking release identity, including when the two scopes have
selected different versions. Disabled and uninstalled installations do not
participate; an ambiguous winning scope fails closed. Artifact tenant intent
and tenant deactivation now lock the union of both active candidate graphs
and recheck their active identities before changing selection. An enabled or
revealed candidate must match the frozen dependency graph in that tenant's
effective selection. Reverse dependency checks cover exact transitive locks;
platform deactivation also checks affected tenant dependencies, and inactive
uninstall retains the rollback-predecessor fence. A compatible existing
fallback may retain the exact locked identity, but new admission still uses
the exact requested scope. Owner status/intent, dependency guard, receipt,
generation and outbox remain transactional. This is not a native/co-requisite
policy or live node-readiness proof. The single and batched
resolvers use the same selection. The multi-chunk read is not a repeatable-read
snapshot and needs further transactional fencing. Lifecycle-hook dispatch also
uses this resolver, so a hook targeting a shadowed release fails closed; its
rollout/transition behavior needs end-to-end verification. Lifecycle hook
dispatch under the static tenant aggregate renews the exact live claim
immediately before starting and again when the hook succeeds; a heartbeat
cannot revive an expired or missing lease. Revision advance checks the live
claim in the state transaction; successful lifecycle and post-hook-retry
completion recheck ownership and release the claim in the same transaction as
their journal changes. An expired or replaced claim rolls those changes back.
The lease check is at statement time, not commit time. PostgreSQL heartbeat and
advance now materialize a row lock before evaluating the lease deadline. The
equivalent SQL was exercised with separate sessions against a disposable
PostgreSQL 18.6 server, including lock waits past expiry and a rolled-back
settings write. That SQL experiment does not execute Rust or SeaORM; the Rust
lock-wait regressions and application integration remain unrun. These checks
only reject an observed stale
holder: a lease may expire while external work still runs,
and dropping a hook future does not prove its side effects stopped. Expired
journal claims are no longer reclaimed or released by the watchdog; hook and
uncertain commit failures retain the fence. This deliberately blocks recovery
until external quiescence is established and the operation is reconciled. No
safe automated reconciliation procedure exists yet; an operator flag or lease
expiry is not proof of quiescence. Other node actions, existing deployments
running older writers, and external effects remain outside this guarantee.
PostgreSQL concurrency tests are still required. The server lifecycle reaper
retains an ID-ordered page cursor across polls, including no-op pages, and
wraps at the end. Only stale `Validated`, `Running`, and
`CommittedHookPending` operations enter the bounded query. Historical
operations, including failures already requiring operator reconciliation,
remain visible to the journal but cannot use the page budget or block
unrelated eligible rows. Their claims are not released. The one-shot
`reap_stale` API does not retain a cursor. Each page still locks eligible
journal rows before claims and performs SQLite identity checks. The cursor is process-local
and advances only after commit; restarts begin at the first page, errors retry the
same page, and persistently locked or corrupt rows can still impede progress.
The page limit bounds returned rows, not database scan/sort cost; SQLite also
performs per-candidate identity validation. ID ordering does not prioritize the oldest
eligible journal entries. Eventual coverage
assumes successful scans, unlocked rows, a running worker and a finite traversal
(not an indefinitely growing tail). Rust and real PostgreSQL concurrency tests
remain unrun. Event and schedule
projections now share the order-independent scope and ambiguity selector with
runtime and select before descriptor parsing: an invalid winning descriptor
cannot restore the platform fallback. Both projections validate the winning
descriptor's slug, version and digest against the installation and its payload
digest against admission, even if no binding matches the event. The schedule materializer warns and omits
an ambiguous or invalid slug while continuing other bindings. For events, an
incomplete subscription projection is an error before any enqueue or downstream
publish, rather than silently acknowledging potential lost deliveries. This
can block unrelated events for the tenant (and an invalid platform winner can
affect multiple tenants); relay attempts are finite and failed outbox rows need
operator recovery after repair. The relay regression publishes its fixture
through the Outbox transport, preserving database-owned storage time and
permanent event identity instead of inserting a host-timestamped queue row.
A delivery insert conflict is replayable only
when the existing row belongs to the requesting tenant and has the same source
digest; a global source-ID collision in another tenant fails closed even without
RLS. The unique identity remains global, so such a collision requires repair
rather than creating a second delivery. Replay resolves the then-current subscriptions,
not a snapshot of those at the original event time. Schedule omissions do not
promise replay of missed slots: an unseen binding starts its cursor when first
materialized. Both projection queries return at most 10,001 eligible rows to
Rust: 10,000 is the supported limit and the extra row detects overflow. Event
overflow fails the relay projection before publication; schedule overflow fails
the poll before cursor or slot writes. This is a row-count bound, not a bound on
descriptor bytes or database scan work. Event and schedule enqueue and schedule
claim also compare descriptor identity with installation and admission. Event
claim repeats the comparison in its work-item read. A corrupt descriptor or
identity mismatch returns a storage error instead of cancelling/dead-lettering
the item; the claim transaction rolls back and pending work requires repair.
This can stall a tenant queue. This is not full parity: runtime validates the
complete installed artifact and exact release, whereas these checks cover the
descriptor and selected identity columns only. Projection, claim and dispatch
are not transactionally fenced against later changes. Rust queue/projection
tests and PostgreSQL/RLS and concurrency verification remain outstanding.
Artifact binding admission requires an enabled artifact definition for the exact
release and a matching installation fact; the non-lifecycle executor rechecks
both against its resolved installation. A static definition with the same slug
cannot grant artifact execution. Host and sandbox now use the same
artifact-aware serving resolver. A prior effective-policy admission is rejected
if the freshly resolved policy revision differs, even when the target remains
enabled. Owner-revalidation work has no prior revision and must independently
pass the current policy. Lifecycle hooks have a separate admission path.
These checks still depend on owner provenance, and are not a transactional
lock over subsequent execution.
The server's `get_latest` cache hit does not check an independently obtained
current owner revision. It exposes only policy; consumers requiring both policy
and defaults use an uncached resolution that supplies the same manifest defaults
to policy construction. Owner reads are not a single database transaction.
Observed invalidations fence local in-flight cache fills. The generation
read guard remains held through hit validation and entry publication; all
invalidation operations acquire that same generation exclusively before
accessing entries, so stale fills cannot follow an observed invalidation.
Delayed or missed events, concurrent database changes, and post-check changes
remain freshness gaps; TTL is not a transactional authorization guarantee.
All nine effective-policy cache unit tests passed locally with Rust 1.100.1
on 2026-12-23. Operator policy transports receive
`rustok_api::ModuleEffectivePolicyView`: its
policy revision, per-module effective result, a redacted selection source
derived from that same decision, and stable denial taxonomy. Tenant Admin
uses the source alongside availability without rereading defaults or overrides.
A selection source is not proof of availability: dependencies, maintenance, or
another denial can still block a default or an explicit override. The host composes one `SharedModuleEffectivePolicyReader` with the
active manifest's normalized co-requisites, and native Admin and GraphQL
transports consume that exact projection rather than recomputing availability.
Core identity is part of the definition catalog, not a transport-side bypass of
an unavailable owner decision. For an admitted protected document the
same reader offers a separate minimized comparison projection,
`ModuleDocumentPolicyProjection`, through `resolve_document_policy`.
The host adapter brackets the policy evaluation with the durable
composition, lifecycle cursor and static-intent observations already used
by native request authority. It does not use a TTL cache. The opaque
tenant/nonce-bound digest includes those observations and the policy
revision and enabled slugs; an unchanged enabled set after disable/re-enable
does not establish continuity. Native ordinary navigation does not disclose
raw revisions or denial details. This is not a permission grant or fence.

Installed static composition reaches browser transports only through
`rustok_api::StaticInstalledModuleView`. The server adapts its private active
manifest once, supplies `SharedStaticInstalledModuleReader` to native Admin,
and GraphQL maps the same view. Source-control and filesystem locators remain
host-private manifest facts.

Static tenant-lifecycle browser reads similarly pass through the
host-composed `SharedStaticModuleLifecycleReader`. Its server adapter uses the
same active-manifest normalization and co-requisites as GraphQL, projects
browser-safe lifecycle revisions, and fails closed rather than allowing native
Admin to deserialize defaults or invent a missing revision.

The full browser-safe static module registry is a separate
`rustok_api::StaticModuleRegistryView` read contract. The host composes one
`SharedStaticModuleRegistryReader`, resolves one active manifest, and applies
catalog metadata, effective policy, lifecycle revisions, and locale projection
before GraphQL or native Admin receives it. Transports cannot rebuild the view
from build-time manifest metadata, direct lifecycle rows, or UI defaults.

Node readiness is a separate host-owned snapshot. It carries Core readiness,
artifact graph, CAS, executor ABI, and node/policy revisions. The node must
observe the base policy revision before the final policy revision is materialized;
stale observations fail closed rather than becoming a cache or runtime hint.

The release-safety target gives prepared-cache entries a stable fingerprint of
the exact executor binary, WASM/Rhai engine build, engine configuration
revision, isolated-worker image/target where applicable, and runtime ABI. A
node/pool generation is a separate mandatory readiness identity: a compatible
prepared entry may be rehashed and reused, but smoke evidence must be repeated
for the new generation. Automatic transition requires both candidate and
predecessor to pass on every fingerprint/generation that may serve or recover
the operation.

Revision-aware outbox consumers must use `ModulePolicyRevisionGate`: policy
revisions are opaque identities, so a transition is applied only when its
predecessor matches the durable cursor. Exact replays are acknowledged as
duplicates and divergent or out-of-order transitions are rejected as stale.
`SeaOrmModulePolicyRevisionConsumer` persists the cursor under tenant RLS and
advances it atomically with the gate result; it is consumer state, not another
event journal. Hosts obtain this durable consumer through
`ModuleControlPlane::policy_revision_consumer`, so commit-time lifecycle
serialization cannot bypass the owner facade.

The caller-supplied SeaORM connection and owner-opened transaction form the
transactional storage boundary. `ControlPlaneInfrastructure` carries the
object-safe `rustok_core::events::TransactionalEventWriter`; owner commands publish
their envelope through that port in the same transaction as state and audit
facts. Redacted runtime audit remains behind `ExecutionObserver`, and domain
audit facts live in owner rows and Events envelopes.
Platform-scope artifact and static-distribution events use the root event
contract's nil-tenant sentinel only through its explicit event allow-list;
tenant-scoped events fail closed if that sentinel is supplied.

`SeaOrmModuleTransitionService` is the sole host-facing transition query and
convergence boundary. Its reads enforce exact tenant scope, including the
platform `None` scope, and host lifecycle/settings guards propagate owner read
failures instead of treating missing evidence as permission to mutate. SQLite
stores the service's UUID identities as BLOB values consistently across parent
and foreign-key columns; revisions, security epochs, and retry counters use
checked conversions at both persistence edges.

Secret values never cross the artifact capability response. The sandbox-visible
`platform.secrets.acquire_handle` operation returns only logical reference and
revision. A host adapter that needs the value must use
`ModuleControlPlane::artifact_secret_use`: the owner reauthorizes the immutable
execution, reloads the exact binding revision under tenant RLS, closes the
transaction, and lends the resolved `SecretString` only to a fixed-purpose host
consumer whose result type is `()`. The resulting receipt contains only logical
reference, revision, and purpose; resolver keys, values, and consumer output are
not serializable through this boundary.
The production server registers this capability through
`ModuleControlPlane::artifact_secret_handle_policy`. The dynamic resolver first
checks the exact active installation and durable grant; the handle read then
locks the binding row and the same execution-authority fence in one short
transaction. Secret value use reloads the exact revision, closes the transaction
before calling the external resolver, then re-locks and compares the binding
facts and reauthorizes immediately before the fixed-purpose consumer. No SQL
row lock spans the resolver or consumer. The repeated checks derive
installation-backed capability authority and the independently persisted
opaque secret instance from owner installation state. Neither the guest nor a
secret resolver supplies this identity; no data contract is required.

`OciDistributionArtifactRegistry` resolves only digest-pinned references. It
requires the returned manifest digest to match the requested reference, reads
the descriptor from the manifest config, and downloads exactly one payload
layer whose digest and media type match that descriptor. Admission limits reject
an oversized descriptor and the OCI-declared layer size before `pull_blob`, then
stream the received bytes into a private temporary file while enforcing the
same size limit and SHA-256 digest.

`OciDistributionArtifactPublisher` publishes the descriptor-selected payload
and hands its verified source SBOM/provenance evidence to the shared publication
boundary. The source-side SLSA v1 statement remains payload-bound while the
boundary validates it, then supplies only its predicate to Cosign. Cosign owns
the final in-toto envelope and binds that signed attestation to the returned
digest-pinned OCI manifest; package admission separately re-fetches and
verifies the descriptor-selected payload. The isolated build worker uses a
deployment-owned KMS provider reference to sign the manifest and emit current
SLSA v1 and CycloneDX signed attestations, then resolves Cosign's compatible
OCI signature manifest to a digest-pinned publication receipt. The standard
Cosign tag is used only while resolving the signature manifest and never
becomes installation identity.
After upload, the publisher reads the manifest back by the SHA-256 of the
exact bytes it submitted and verifies that identity before returning it to
Cosign. The signer and verifier route selector share the Modules-owned
`OciArtifactReference::validate_canonical_repository` contract. An exact
canonical repository and explicit signing mode are pinned by deployment;
foreign targets fail before credentials or uploads. The upload tag is not used for readback. The component/payload digest
and this OCI manifest digest are separate immutable identities and are never
compared for equality. Platform
build staging rehashes and matches the submitted payload against the completed
build component while preserving the receipt manifest digest for signature,
admission, and final-publication joins.
That receipt records build-service signature evidence only; author signatures
and marketplace approvals remain separate owner-governance facts.

To rehearse upload and independent read-back, run the ignored
`disposable_registry_round_trips_published_rhai_workspace_by_digest` test
against a throwaway OCI Distribution registry on a loopback IP and port.
Use HTTPS with a certificate trusted by the test process (a disposable CA
in the Linux test process's `SSL_CERT_FILE` is sufficient); do not disable
certificate verification. The test requires anonymous write access to that
throwaway instance, writes under a unique `rustok-smoke/workspace-*` repository,
and must not target an existing registry or proxy. Delete the throwaway
registry's storage after the run.

```sh
RUSTOK_TEST_OCI_LOOPBACK=127.0.0.1:5543 SSL_CERT_FILE=/path/to/disposable-ca.pem \
  cargo test --locked -p rustok-modules --test oci_admission_tests \
    disposable_registry_round_trips_published_rhai_workspace_by_digest -- --ignored
```

The test checks manifest identity, canonical descriptor, media type, and exact
returned executable bytes. It does not run Cosign or attestations, prove KMS
identity, or admit a release.

Global artifact security is a separate owner aggregate. Registry yanking is an
ordinary discovery/install state and does not silently disable an already
admitted tenant intent. `ModuleControlPlane::artifact_security` owns explicit
quarantine, quarantine-clear, and terminal emergency-revoke commands with
revision CAS, platform authorization, exact idempotency replay, and outbox
events. The owner calls the host authorizer inside the transition transaction:
identity first, then the platform slug activation fence, then current role
authority before replay or state mutation. The host must retain direct
credential and current RBAC row fences through commit.
The owner then calls the host's final authority check immediately before both
new-state and exact-replay commits, after lock waits and all writes, so a
time-bounded direct credential cannot expire while the transaction is pending.
Therefore an exact idempotency replay still requires current authorization
and a still-live credential at its commit boundary.
The read-only security resolver feeds effective policy with redacted
status/revision/release facts; quarantine and revoke block new execution, while
a revoked state cannot be cleared. The security and registry status are read
together in a single statement. Complete global-table visibility is required:
active PostgreSQL RLS on either security or registry release state, or on the
registry execution witness, cannot be interpreted as clear/unlisted absence.
Commit-time security and registry witness checks require READ COMMITTED.
Migration 000339 preserves the release witness under ordinary DML: initial
revision one must be quarantined or revoked, a changed state requires its
exact successor, and revoked state, identity, removal, and replacement are
terminal/forbidden. PostgreSQL late DML takes the existing nonwaiting slug
advisory gate; SQLite rejects implicit replacement even with recursive triggers
disabled. The migration validates surviving witnesses without fabricating lost
history. These guards do not authorize direct SQL security commands or replace
the owner epoch, command receipt and outbox transaction.
Successful build results must carry the complete component, SBOM, provenance,
interface, and validation evidence. Failed and cancelled results reject those
success artifacts and require a structured diagnostic matching the terminal
failure, so a stale successful payload cannot be admitted through a failed result.
`ModuleBuildResultReader` is the sole cross-owner read port for a completed
immutable request/result pair. Alloy uses it to bind a reviewed Component
candidate to its matching source-CAS digest, scenario comparison, publication
receipt, and build-result revision; it never receives a caller-provided worker
result or queries `module_build_requests` directly. The read port establishes
owner completion facts only. Deployment proof for the hardened OCI job remains
an operational evidence requirement and is not inferred from this API.
Before that publication window the worker obtains a repository-scoped,
short-lived lease through its deployment-owned credential broker. Credentials
never enter module contracts, descriptors, build requests, runner output, or
artifact persistence.

The internal OCI registry transport applies the complete
`OciRegistryTransportPolicy` itself: HTTPS only, verified TLS, no redirects,
no process or system proxy, bounded connection/request deadlines, bounded
retries, transfer/decompression ceilings, and one concurrent request. It
rejects non-identity content encoding, holds its concurrency permit for the
complete stream, accepts upload locations only on the original HTTPS origin,
and never forwards Basic credentials to a different host. Bearer token service
requests may be cross-host only without those credentials. `oci-distribution`
supplies only the OCI data-model and registry-auth DTOs; its HTTP client is not
used by repository-owned production code.

During admission, `ModuleInstaller` verifies the OCI package and places its
payload in an `ArtifactBlobStore` under the descriptor payload digest.
The verifier decision and durable admission evidence expose signature,
provenance, SBOM, license-policy, and vulnerability-policy results separately;
all five must be true and all five participate in governance evidence identity.
`ArtifactRuntime` reads only that admitted digest-pinned blob for execution;
the external OCI registry is a distribution source and is not consulted at
runtime. Missing or corrupted blobs fail closed before a sandbox request is
created.

Every dynamic execution is selected by an admitted `ModuleRuntimeBinding`.
`ArtifactRuntime` wraps the owner payload in the strict versioned
`ArtifactBindingDispatchEnvelope` before the sandbox runs, so artifact code
cannot select its binding or phase. It validates the enclosed owner payload
against the binding's exact descriptor-bundled Draft 2020-12 schema; after
execution it validates the decoded owner output against the corresponding output
schema. The same bounded compiled-validator implementation is shared by the
artifact settings and installation-scoped structured-data owner paths.
`ModuleLifecycleDbWriter` keeps static
host-manifest normalization and artifact settings writes as separate
entrypoints. The artifact path acquires the active platform/tenant activation
fences, resolves one exact admitted installation, and validates only against
that installation's immutable descriptor-bundled schema. It persists the value
under the tenant, stable data owner, and exact settings instance rather than a
slug row; caller-supplied schemas and pre-normalized bypasses are rejected.
Admission creates opaque owner/instance identities. A compatible activation
inherits them only from its direct predecessor with the same admitted registry
repository and settings-schema digest; a schema-changing activation fails
closed until the separate guarded settings-migration operation exists.
`ModuleControlPlane::artifact_lifecycle` is the facade composition entrypoint;
the lower-level settings store is crate-private. Native/static manifest settings
remain the explicitly separate `tenant_modules` contract.
Artifact persistence is limited to a revision plus a bundled schema digest for
brokered namespaced values; descriptor decoding rejects unknown fields, so an
artifact cannot attach SQL, DDL, native migrations, a bucket path, or a host
storage handle.
Dynamic artifact UI is similarly declarative-only: the current contract accepts
`admin_settings`, `admin_actions`, `admin_status`, `admin_help`,
`admin_navigation`, `admin_table`, `admin_form`, and `storefront_slot` surfaces
with immutable localization and declared permissions. Descriptor fields cannot
carry a component, URL, iframe, or native frontend package. The owner projects
an admitted contribution only into `rustok_api::ArtifactUiContributionView`.
Its redacted execution evidence uses the same framework-neutral
`rustok_api::ArtifactBindingExecutionAuditEntry` contract. Those DTOs exclude
catalogs, localization keys, permissions, binding IDs, executable UI material,
inputs, outputs, actors, traces, credentials, and grants. Native UI remains a
static promotion concern.
Schemas are keyed by their canonical digest, compile into a bounded node-local
LRU cache with linear-time regex limits, and use a `jsonschema` build without
filesystem or HTTP resolver features. Non-local `$ref`, `$dynamicRef`, and
`$recursiveRef` values are rejected during descriptor admission.

`ModuleControlPlane::promotion` owns the only static-promotion request and
approval path. A request is eligible only for an active platform-built release;
the owner reloads its platform build staging row and completed tenant-scoped
build request/result, then binds the exact source reference, source digest,
dependency-lock digest, Cargo package, normalized crate-local native entry type,
component digest, and OCI publication receipt. The release's uploaded input
checksum is not the compiled component digest: promotion and distribution use
the canonical published descriptor/admission projection's payload and OCI
manifest instead. The staging row must belong to the current submitted request
and bind its exact source reference, lineage, component, manifest and signature
identity. The tenant-scoped completed build is re-read through the build
owner's request/result digest, project, attempt and idempotency validation,
not only JSON structure. Source identity must be the exact
`cas://sha256:<hex>` reference. Approval
requires immutable ownership, dependency-audit, test, and static-review evidence
plus revision CAS, exact-replay idempotency, and separate fail-closed host
authorization for request and approval. The persisted requester cannot approve
the same promotion. `ModuleControlPlane::static_distribution` is the only owner
that can consume approved records. It replaces the complete selection under a
separate CAS head, revalidates every release/build pair, pins platform source,
toolchain and target identities, carries the Cargo package and native entry type
into every distribution item, persists the explicit `static_native` executor
mode, binds all of those facts into its composition digest, and records an
immutable build-lineage-linked build intent plus outbox evidence. That lineage
is reproducibility history, not the production direct predecessor. Selection
also requires its own fail-closed
host authorization decision. These services have no compiler,
active-composition mutation, native loader, compatibility alias, or alternate
versioned path. The
`ModuleControlPlane::static_distribution_worker` implementation separately
owns bounded claim leases, heartbeats, expired-lease attempt closure, and exact
terminal replay. Successful completion requires artifact, SBOM, provenance,
signature-manifest, and test evidence, but still cannot activate a release.
`ModuleControlPlane::static_distribution_release` admission ledger
accepts only the current successfully completed build, calls a
mandatory external verifier before opening the mutation transaction, then
relocks and revalidates the exact build, every selected promotion, and its
published build evidence. Signature, provenance, SBOM, test, and dependency
policy decisions must all pass under the exact requested policy revision. The
owner stores the candidate as admitted without changing the serving head,
stores immutable admission evidence and exact-replay idempotency, and publishes
`module.static_distribution.release_admitted`. This release ledger
reloads the exact immutable build items before returning a release. A runtime
host builds its definition catalog through
`ModuleDefinitionCatalog::from_static_distribution`: compiled platform modules
remain `platform_native`, while every promoted module becomes
`promoted_native` with exact promotion, registry release, distribution release,
release revision, native artifact digest, and `static_native` executor facts.
The same catalog can be supplied to the owner lifecycle and effective-policy
services; lifecycle dispatch still resolves the implementation only from the
compiled registry. Wire decoding uses the same validated insertion path as
native catalog construction, rejecting duplicate map keys, key/slug mismatch,
invalid source identity and cycles before the catalog can reach policy.
Decoding does not establish source provenance. All eight definition catalog
unit tests passed locally with Rust 1.100.1 on 2026-12-23.
Admission does not deploy code or mutate the running composition. `ModuleControlPlane::static_distribution_rollout` freezes the
then-serving direct predecessor and exact `(node, role)` assignments, persists
desired/observed rollout, and advances the serving head only after every
assignment converges healthy. Each agent claims one exact assignment under a
short owner lease; the same agent can replay an unexpired claim after losing a
response, while a different agent must wait for expiry. The lease work item is
limited to the assigned node/role identity and never includes other-node
observations. Recovery revalidates
and redeploys retained predecessor bytes; it never queues a build. Revocation
remains a separate revision-CAS security operation. Deployment agents report
evidence and never own release selection.

The accepted
[module release rollback safety decision](../../../../DECISIONS/2026-08-06-module-release-rollback-safety.md)
defines the production incident-recovery boundary. The worker publishes one
complete role bundle and one receipt containing
its per-role artifact and evidence identities. Release admission stores that
immutable bundle and build lineage but does not supersede the serving release
or advance desired/observed rollout state. The production operation freezes
the direct predecessor from then-observed serving state; later unused
admissions cannot alter it. The owner retains, pre-stages, and
revalidates that complete direct-predecessor bundle before rollout, then
redeploys those exact immutable server, worker, selected Leptos,
generated-registry, and browser-asset bytes through the normal desired/observed
reconciler. Rebuild remains reproducibility evidence or a separately admitted
maintenance update through the same owner lifecycle; it is never a rollback
fallback. The duplicate `rustok-build` release head/rollback surface and the
rebuild-on-rollback request have been removed atomically.

For dynamic target admission, one governed publisher/module semantic version
binds one immutable artifact release ID and digest set. Equal replay is
idempotent; the same version with different bytes is rejected. Static identity
instead belongs to the complete distribution: one distribution lineage/version
binds one `distribution_release_id` and bundle-root digest. The same unchanged
native module artifact/version may appear in multiple later co-release bundles.
Operator projections show dynamic semver/release ID/digests or static
distribution version/release ID/root plus the complete per-module
version/digest diff for current, candidate, and direct predecessor.

The current `ModuleControlPlane::static_distribution_rollout` slice persists a
singular artifact against a sorted node set. The target replaces that shape
atomically with one role-bundle rollout whose canonical assignments bind
`node_id`, failure domain, role, candidate role digest, and predecessor role
digest. Required role or production-surface changes create a new bundle;
placement, node-count, and wave-weight changes affect only rollout state. Node
agents report exact per-role identity matches through the owner port. Each
observation is revisioned and transitions through `prepared`, `healthy`, and
`active`; a healthy wave permits activation, and only an active complete fleet
becomes `converged`. A failed candidate starts the one permitted recovery or
ends in `recovery_required`; post-convergence drift becomes `degraded` and
fails readiness. A degraded rollout stays claimable: its failed assignments
may be re-claimed under fresh leases and re-prepared until the fleet is
healthy and active again, reconverging on the release already committed as
the active head without a second release activation; an operator recovery
to the direct predecessor remains available throughout. Duplicate reports
replay their immutable receipt, while stale
or out-of-order revisions fail closed. Desired and observed rollout state,
node-role observations, and operation journals are transactional and emit
outbox events. The outside-candidate deployment controller, node transport,
slot replacement, and worker-generation fencing remain outside the
control-plane crate and available when candidate processes fail. Update,
rollback, disable, revocation, finalization, and collection share one
conflict-fenced operation namespace.

`ModuleDesiredObservedState`, `ModuleReconciliationPhase`,
`ModuleReconciliationEvidence`, and `ModuleReconciliationFailure` are the
single reusable desired/observed vocabulary. The static rollout retains its
native release, topology, role, and activation policy while using that shared
contract. `ModuleControlPlane::artifact_node_reconciliation` is the dynamic
artifact/sandbox consumer: it persists a complete owner-selected node and
admitted-installation set, including release/payload digests, payload kind,
admitted payload media type, admission, dependency-graph and capability
revisions, executor ABI, policy revision,
fenced claims, observations, and outbox events. The owner alone turns a fully
healthy set active and advances the observed head. Forward work (pending or
prepared) takes priority over a healthy/active observation claim on the same
node, including same-agent replay, so a completed first installation cannot
starve the next installation. Claim and heartbeat deadlines are derived from
the database clock after row admission and read back exactly with the durable
assignment and payload locator; a heartbeat cannot settle after its original
lease expires or shorten it on a backwards clock. Claim/replay and heartbeat
return the final database clock sample paired with the exact persisted expiry;
a nonpositive or over-TTL window fails closed. The heartbeat sample must
also precede the original deadline. Dynamic agent protocol revision 2 uses
this window for a monotonic per-RPC deadline without trusting node wall
time. Report settlement checks
the original deadline after the outbox writes, exact assignment and aggregate
phase/heads, current admitted identity and physical locator, and durable
idempotency receipt. The authorizer receives the owner transaction, checks
before owner locks and rechecks before settlement (topology resolution stays
outside). Healthy/Active observation claims rotate by oldest report and
observation revision ties. The same exact live claim may report fresh Healthy
evidence without changing an existing Healthy/Active owner phase or head.
Stock monitoring verifies the exact payload/runtime, retries an unavailable
check once, then reports failure if still unavailable; successful iterations
yield to a bounded poll. The refreshed observation revision intentionally
invalidates previously captured exact readiness evidence. Physical process
quiescence is still not established by a node observation. An authorized fresh topology request may replace an
in-flight desired set only when a current admitted installation identity
provably differs or is absent under complete owner visibility. The owner
fences the union of previous and new installation slugs in lexical order
before locking and rechecking the state head. It atomically records the
obsolete set as Failed with a status event and a distinct state revision,
then creates the new Preparing set and request event with the next revision.
A malformed record or filtered absence is not staleness evidence. The
previous observed predecessor and historical assignment/claim facts are
retained; old execution authority cannot renew or report against the new
head, and terminal failure is not physical worker drain. Reconciliation
sequence allocation uses durable history rather than nullable heads. A new
request may reselect an otherwise identical observed predecessor when the
current desired head diverges; only a truly converged identical request is
a no-change decision.
A changed installation lifecycle identity makes an old desired set stale
rather than allowing a node cache or sandbox worker to continue it. `SeaOrmArtifactNodeReadiness` is the
read-only runtime gate for a configured server node: it permits only an active
assignment from the converged observed head whose desired, observed, and live
installation/admission identities (including payload kind and media type) plus
the current canonical policy revision still match exactly. It does not consult
a node cache or add database, policy, or
product/AI ownership to the sandbox.
The server composes that gate before every non-lifecycle artifact dispatch.
It also uses a bounded digest-keyed `VerifiedArtifactNodeCache` before durable
CAS and rehashes every hit, so neither a corrupt cache entry nor a cache miss
can supply readiness. `rustok-artifact-node-transport` consumes the narrow
`ModuleControlPlane::artifact_node_agent()` port through certificate-bound
claim/heartbeat/report framing. The independent
`rustok-artifact-node-controller` owns deployment composition of the immutable
certificate-to-agent/node map without receiving topology, reconciliation
authoring, CAS, sandbox, or policy capabilities. The separate
`rustok-artifact-node-reconciler` composes the other mTLS service: a verified
operator certificate maps to one audit actor and an explicit allowed-node
scope, while its bounded topology request has no caller-selected actor or
artifact identity. The owner validates topology and reloads every selected
admitted installation under its own transaction. The canonical topology digest
is bound into the owner request idempotency identity and must match resolver
output. Neither process is a second source of desired state. Node-local materialization is performed only by
`rustok-artifact-node-agent` through the narrow agent port and durable CAS.

`degraded` is a later health/incident projection on a terminal rollout result,
not another lifecycle-operation state. It can trigger only a newly authorized
containment or direct-predecessor operation. `quarantined` and `revoked` are
separate global security projections for the same reason.

The controller, reconciler, and node agent come from one separately signed,
digest-pinned operations-tool release installed by the host provisioner/service
supervisor, not from the application role bundle. Owner preflight binds their
exact package/component/target digests and external protocol revision. Tool
upgrades use the `operations_tool_maintenance` class in this same canonical
operation ledger and fleet conflict fence, retain their exact predecessor, and
prove owner/controller/reconciler/agent protocol compatibility. The host
supervisor applies only exact desired assignments as a narrow executor; this
crate records and revalidates lifecycle facts but does not install or
self-update the tools. Operations-tool publication acknowledges only an exact
persisted signed release; conflicting release IDs or versions fail closed.
Signed timestamps must be representable at microsecond precision before
publication, and PostgreSQL uses typed timestamp binds. Ordinary operation/
assignment times use the common storage precision. Supervisor reports echo
both the current recovery attempt (0 for forward maintenance, 1 for the
single predecessor recovery) and the desired component digest; a byte-identical
component cannot let a late forward-generation report converge recovery.
The assignment read supplies that attempt from the same owner record.
These owner-side checks do not replace authenticated supervisor transport
or provide a production maintenance dispatcher.

Artifact permission descriptors carry immutable localized labels and
descriptions. The current installation command sends them through the shared
`ArtifactPermissionRegistrationPort` after its installation commits; the
installation ID is its idempotency identity. The admission row and result
record that projection separately as `not_required`, `pending`, or
`registered`: a failed projection leaves the durable admission acknowledged
as `pending`, and an idempotent retry loads the stored descriptor and
completes the projection without consulting the registry again. That durable
state does not by itself complete the accepted separation of release
admission from scoped installation. In
the accepted target, admission commits only inert definitions keyed by exact
release/module/definition digest and never invents a scope or grant. Scoped
install projects those definitions idempotently under
`(scope, installation, release)`, while enablement resolves separately owned
role/actor grants against the active serving generation. Rollback reselects the
predecessor definitions; disable/remove/uninstall and retention preserve
referenced grant/audit history. The port adds RBAC vocabulary only and cannot
assign a permission to a role or actor.

The target permission preview also compares predecessor/candidate stable keys,
exact canonical authorization fingerprints, and affected roles. A grant may
carry only when stable identity and every authorization-relevant
scope/key/resource/action/binding constraint produces the same fingerprint and
an RBAC-owner continuity receipt authorizes it. Localized display text is
excluded or governed separately. The receipt and every carry/rollback commit
bind the current monotonic scope grant/role-membership epoch under the RBAC
owner fence. Any fingerprint change requires explicit approval; removed grants
become dormant. Rollback selects predecessor definitions and evaluates current
grants; it never restores a revoked grant or membership. Admission and install
never grant access implicitly.

Durable artifact binding idempotency is tenant-scoped at both query and database
policy layers. `module_artifact_binding_operations` uses PostgreSQL RLS, and
claim, completion, reconciliation marking, and replay set the transaction's
`rustok.tenant_id` before touching request identity or stored responses. The
tenant remains part of every unique key and mutation predicate; RLS is the
independent fail-closed boundary rather than a substitute for those predicates.
Each binding receipt is partitioned by tenant and actor and carries a canonical
semantic request digest. Trace and correlation values are retained only as
first-attempt audit evidence; changing them on retry does not turn replay of
the same semantic binding into a conflict.

**Recovery boundary:** the 60-second lease is advisory metadata and its expiry
never authorizes a new execution. A live pending receipt returns `InProgress`;
expired pending receipts transition to `reconciliation_required`, and execution
errors do the same rather than deleting them. This prevents automatic
same-key re-execution. The exact original executor can still commit its proven
response after advisory expiry; its operation ID and full request identity must
match. Ambiguous operations with no proven response remain blocked until an
owner-specific reconciliation workflow is implemented. That workflow must fence
late completion before it authorizes any competing action. The stable
host idempotency key is propagated through `ArtifactBindingExecutionContext`,
`SandboxContext`, and Rhai's read-only `IDEMPOTENCY_KEY` constant. That identity
is useful to effect owners but does not itself make guest effects idempotent or
provide exactly-once semantics. Installer recovery and capability-owner
idempotency/reconciliation remain incomplete; do not clear or take over these
receipts based only on elapsed time.

Structured-data and object-data list calls validate bounded keyset continuation
inside the requested logical prefix before invoking any capability broker. A
custom broker therefore cannot receive a continuation that escapes the admitted
namespace even if it does not repeat owner validation internally.
Structured-data deletion is a distinct granted and host-authorized operation.
It requires an exact positive record revision plus UUID idempotency key, removes
the logical record and all of its materialized indexes atomically, and persists
a policy-revision-scoped tenant-RLS replay receipt.
Structured/object put receipts use the same policy revision in their durable
idempotency identity. Export evidence and destructive namespace-purge receipts
also record that revision, preventing a result authorized under one capability
policy from being reused as evidence for another.
`ArtifactDataQuota` is selected by the host for the exact broker policy; it is
not descriptor or capability input. Structured record/byte, live object/byte,
active upload-session, and staged-chunk limits are evaluated as projected
namespace-wide usage under the owner namespace lock. Replacement subtracts the
old byte contribution, atomic batches cannot partially consume capacity, and
logical deletion releases live capacity without bypassing retention-aware
physical GC. A restore authorizer returns the exact target quota and the owner
checks the canonical snapshot manifest again inside the restore transaction.
Deployments inject stricter exact-scope limits through
`ArtifactDataQuotaPolicy`; `ModuleControlPlane` exposes matching composition
entrypoints for both structured and object capability resolvers.
Object-data deletion is a distinct granted operation. It requires the exact
positive logical-object revision and a UUID idempotency key, persists a
tenant-RLS replay receipt, and queues the now-unreachable private key for the
same retention-aware GC used by replacement and namespace purge. It never
returns or deletes the physical storage key inline.

The namespace purge covers structured records and private-object metadata/keys
only; it is not artifact-settings-purge evidence. Its destructive request names
only an exact installation; the owner derives the current namespace scope from
that installation's admitted descriptor and capability grant, binds the
durable receipt to `(tenant_id, installation_id, idempotency_key)`, and repeats
the inactive-plus-uninstalled lifecycle fence inside its write transaction.
The server authorizer binds tenant and installation to owner-derived facts.
Before receipt lookup or installation/namespace locks, the host's RBAC mutation
authority acquires the exact direct-session credential, module policy and role
fences on the supplied owner write transaction and requires admitted and current
`modules:manage`. Every commit, including either receipt replay path, checks the
credential deadline and request scope again. Exact terminal replay remains
independent of mutable target eligibility. The owner retains authority through
commit and never opens an independent authorization transaction. This is not a
proof of global lock ordering, operational traffic/job/write drain or retention
and legal-hold admission; current source regressions remain unrun.
Transport errors hide storage details and receipt integers are checked.
The matching preview is an owner read projection, not a GraphQL-side database
join. The in-progress physical cutover binds serving collisions to the exact
tenant/owner/instance; an active different owner with the same slug has separate
bytes. Both data and settings purge now additionally call one shared
retirement prerequisite at preview and under the destructive apply's owner
transaction. The installation must have an explicit retired work generation
with its retirement timestamp, no remaining tenant lifecycle intent, no
nonterminal or claimed event/schedule rows for the affected tenant, no
unresolved overlapping tenant/platform transition, and no overlapping
lifecycle journal claim. A filtered PostgreSQL RLS view cannot prove
absence. Queue enqueue, claim and schedule materialization hold shared
installation/admission row fences on PostgreSQL until commit; the read
following those fences observes current READ COMMITTED state. NOWAIT
prevents inversion with an already held queue row; SQLite reserves its
writer without mutating the admission row. The destructive owner holds
platform-then-tenant slug and exclusive admission fences through commit.
An enqueue admitted first remains visible and must be drained; a competing
late enqueue fails rather than reviving retired work. No queue age or claim
deadline is treated as physical work termination. Exact terminal receipt
replays still bypass mutable target eligibility, not caller authority.
Data purge additionally inspects the permanent physical-key allocation
ledger under the namespace lock and refuses any reserved, non-abandoned
identity in the exact tenant/owner/instance. Migration 000363 indexes this
scope and predicate. Direct object and upload-chunk admission now reserves
the key in the current execution/namespace transaction, including the exact
open session and replay checks, before dispatching create-only provider I/O.
The identical quota/revision rules run before admission and before
publication; a known conflict or replay does not create another reservation.
Chunk replay also checks the exact published, non-retired physical identity.
PostgreSQL BIGINT quota sums are explicitly cast to checked BIGINT results
rather than decoded as the provider's NUMERIC aggregate.
The provider call remains outside SQL locks. A concurrent admitted reservation
may still produce a provider effect, and any ambiguous or interrupted direct
write conservatively stays reserved. No timeout, missing object or
best-effort compensation constitutes terminal evidence. The existing
restore-abandonment procedure is not authority for ordinary direct writes;
the host-only direct-write absence reconciliation described below
performs no provider deletion; independently authorized cleanup of visible
bytes and deployment evidence remain separate gates.
Migration 000364 introduces a permanent evidence receipt keyed by the
existing physical allocation (not a second key catalog). The
`ArtifactDataDirectWriteReconciliationService::reconcile_absent` command
reconstructs the exact canonical object/part path, locks the namespace and
key, demands complete visibility and absence of competing references, and
requires an explicit host authorizer to authenticate terminal effect,
storage identity, retention and hold evidence. The authorized preflight
commits before calling the common provider HEAD absence observation.
A second owner transaction reacquires current authority and facts, rechecks
the exact reserved allocation, inserts the immutable globally unique
evidence receipt and abandons the key with the same recorded timestamp.
A visible object, unknown HEAD, stale state, changed evidence, revoked
authority, or foreign/copy key cannot authorize settlement. Exact replay
requires current authority, returns the original receipt, and dispatches
no new provider operation. The database preserves the existing restore
abandonment predicate and separately gates direct abandonment on the exact
receipt. No guest route, default policy, provider deletion, or version
reclamation is introduced. Production host verification of external
quiescence and authorized cleanup of visible bytes remain required.

Other snapshot/migration/external providers and historical writers still
require their own terminal evidence. The guard is only a database prerequisite
and must not replace independent work/traffic/write quiescence, retention/hold
or secret-continuity policy. The updated purge integration verifies this storage boundary, terminal
replay, and permanent root tombstones. Remaining cutover and recovery gates
stay open. Dynamic artifact settings
have a separate owner service for recovery-point creation, purge, and restore.
It requires an inactive uninstalled source installation, exact
scope/data-owner/settings-instance/revision/schema/descriptor/value identity,
an unresolved-secret-handle digest, a host-authorized retention snapshot, and
KMS-backed authenticated ciphertext before purge. Purge revalidates that
identity and ciphertext, requires its own authorization context (including
policy, retention revision, holds, and KMS key version), deletes no
structured data, and commits a monotonic settings tombstone plus outbox fact.
Restore requires that exact tombstone, creates a fresh non-serving settings
instance, and may bind it only to a compatible inactive installation under the
same owner; after uninstall/retirement it remains unbound and never resurrects
the old installation. It never snapshots or deletes role/actor grants or
external secret bytes, and cannot borrow an artifact-data snapshot as
authorization.

The plaintext-tag cipher and permissive settings authorizer were deleted.
Settings mutations now consume a host-composed owner service through
`GraphqlRuntimeInputs`; absent policy/encryption ports return unavailable, and
the matching preview cannot indicate apply readiness. The owner accepts shared
ports without default implementations. `ArtifactSettingsRecoveryAuthorizer`
locks the current actor and exact typed command on the owner transaction before
receipt or lifecycle locks; the independent `ArtifactSettingsRecoveryPolicy`
checks specific-operation permission even for receipt-only replays. Before
every commit the owner revalidates policy and credential deadlines without
taking earlier-ranked locks. The server's explicit
`ServerArtifactSettingsRecoveryAuthorizer` shares the structured-data purge
direct-session and RBAC boundary, but does not derive the destructive policy
from `modules:manage`. Hosts must inject that independent policy.

Creation, purge, restore and rewrap review exact owner evidence on an
authorized transaction, release it for bounded KMS I/O, and repeat authority
and exact policy under a new write transaction. Creation reauthorizes the
same proposed retention and secret-handle digest rather than silently
substituting new evidence. Retention and continuity bind use one transaction;
collection rechecks the actual locked candidate and current collection policy
before the durable collecting intent. Its resumed terminal transaction
requires live caller authority but preserves the original admitted command
identity and does not redecide the already-committed collection policy.
PostgreSQL uses READ COMMITTED and platform-then-tenant slug fences before
installation/admission locks; retirement is an EXISTS predicate rather than
a nullable joined row lock. SQLite stale writer upgrades fail closed.
A current credential or operation-policy denial at commit rolls back the
effect, audit receipt and outbox together.

The owner also provides an explicit Vault Transit cipher (see below); neither
the cipher nor the server authorizer is automatically composed. Owner-backed
retention/secret-handle/hold/fence composition and production KMS/IAM
provisioning remain incomplete. Local owner-port tests do not establish
production hold or traffic/job/write safety.

The shared recovery lifecycle now exercises failure just before each of its
seven owner commits and exact retry, changed retention after encryption,
changed purge policy after preflight, and interrupted collection replay with
the original audit identity. Opt into the disposable PostgreSQL test with
`RUSTOK_MODULES_TEST_DATABASE_URL` and the exact ignored test
`artifact_settings_recovery::tests::postgres_recovery_authority_fences_and_lifecycle`.
The 2026-12-28 PostgreSQL 17.12 run used the actual recovery/admission/uninstall
and activation-fence migrations and separately registered locker/monitor
connections: a held authority row blocked a fresh purge and the committed
revocation produced no purge receipt or settings deletion. This fixture
policy is not the deployment's RBAC/hold policy. The SQLite owner and live
Vault regression and separate data/settings purge integration were also
green.

#### Vault Transit settings recovery

Use `VaultSettingsRecoveryCipher` with the existing shared-port owner service,
not a separate purge implementation. Supply the exact deployment HTTPS
origin, exclusive CA PEM bundle, a stable non-nil deployment UUID, pre-created
Transit key name, and a deployment-owned fixed credential resolver/key (for
example a `MountedFileResolver` reading a projected workload token). The
supported deployment uses the standard `transit` mount at the root Vault
namespace. Do not accept any of these selectors from settings or a caller.

An independent Vault operator provisions a dedicated `aes256-gcm96` key with
`derived=true`, `exportable=false`, `convergent_encryption=false`,
`allow_plaintext_backup=false`, and `deletion_allowed=false`. The adapter
reads these exact key facts on every invocation; missing fields, unexpected
configuration or stale/foreign version evidence deny. Give the workload
only read on `transit/keys/<key>` and update (not create) on
`transit/encrypt/<key>`, `transit/decrypt/<key>`, and `transit/rewrap/<key>`.
Creation, rotation, export, deletion, and policy administration belong to a
different identity. Keep the authority UUID/origin/name stable for retained
copies; key replacement is not rotation. Retain old decryptable versions
until separately authorized recovery retention/collection permits retirement.

The derived-key context covers all four recovery UUIDs, schema, descriptor,
value and secret-handle digests, plus the exact deployment authority. Vault
generates ciphertext and nonces; the owner stores the canonical provider
ciphertext with a checked authority-bound key version. Encryption and
rewrap select the latest Vault version, reject a lower or mismatched
response, and rewrap never returns plaintext to the client. The owner
independently decrypts and checks the value before persisting creation or
rewrap, and again before destructive purge or restore. Calls forbid
redirects and proxy use, use only the supplied CA, enforce 15-second
credential/request deadlines, cap decoded settings and streamed provider
responses, and return a redacted integrity error. Provider failure has no
plaintext or local-key fallback. The provider's privileged administration
and backend continuity are deployment obligations, not established by TLS
metadata readback.

To exercise the actual cipher and existing owner lifecycle in a disposable
TLS Vault (no production credentials), compile the crate test binary and pass
its executable path shown by Cargo:

```sh
cargo test --locked -p rustok-modules --lib artifact_settings_recovery --no-run
python scripts/verify/run-settings-recovery-kms-fixture.py /path/to/vault /path/from-cargo/rustok_modules-<hash>
```

The fixture uses separate workload and rotation tokens. It checks eight
independent context substitutions, damaged ciphertext, foreign authority,
changed mounted credential, missing permission, nonderived key, real
rotation, and the actual SQLite
owner creation/retention/rewrap/purge/restore/bind/collection and outbox
lifecycle. On 2026-12-28, both live tests passed with Vault 1.20.4, and
26 targeted owner/secret/retention/data regressions passed. Its test-only
policy does not prove production authorization.
The server remains fail-closed until a real independently authorized
policy and operational fences are composed.

The target also installs an owner compatibility guard before a dynamic or
native/static settings-bearing rollout. It binds both N/N+1 schema digests and
the rollback window; every concurrent settings write CAS-revalidates the
intersection until rollback closes. Accepting a one-sided value requires a
separate confirmed maintenance command that fences writers and atomically
closes rollback eligibility. The settings recovery point persists independent
encrypted retention/hold/collection state and roots its exact KMS key version,
schema/descriptor, and lineage; purge/restore revalidate decryptability,
  target-schema compatibility, target admission revision, and secret handles. Retention mutation, KMS
rewrap, and crash-resumable terminal collection are owner-service operations:
retention uses a revision guard and can only extend expiry or add holds,
ciphertext rewrap uses the host KMS port, and collection records a durable `collecting` intent
before terminally nulling ciphertext while retaining the recovery fact.
Collection authorization is host-owned and expiry alone is never sufficient.
An unbound restore can be attached once only after host continuity
authorization and exact data-owner, registry/repository, slug, schema, and
inactive-installation checks; it cannot clear the source tombstone.

The current artifact-data scope is derived from tenant, module slug, contract
revision, and policy revision. That is an explicit cutover gap for retained
data after uninstall. The accepted target introduces a stable opaque data-owner
identity bound to scope and verified publisher/module lineage; reinstall may
attach only with its exact continuity receipt. A different publisher reusing
the slug/revision is denied. Legitimate ownership change is a separate
privileged, conflict-fenced governance transfer with old/new evidence and audit,
not implicit namespace reuse.

The target mutable-state key is
`(scope_id, data_owner_id, namespace_or_settings_instance_id, revision)` for
both platform- and tenant-scoped dynamic installations. First install creates
only mutable boundaries declared by the release; stateless or no-settings
modules persist `not_applicable`, not empty synthetic owners. Active update
inherits the exact owner/instances. `start_empty` is limited to first install or
reinstall; changing the owner/instance of an active installation is a separate
fenced maintenance migration and cutover.

Durable artifact-data backup is owner-only and separate from bounded export
pages. The target snapshot identity is exact `scope_id`, stable
`data_owner_id`, namespace-instance identity/revision, and data-contract
digest; module slug is metadata and never attach/restore authority.
`ModuleControlPlane::artifact_data_snapshot` creates a resumable, idempotent
namespace snapshot under the owner authorization/RLS domain and an exact
namespace revision lock. Structured values, logical object metadata,
materialized indexes, and the
index contract form the canonical manifest; object bytes are copied to private
snapshot-owned keys and re-hashed before the snapshot becomes `ready`. Restore
rejects an occupied target before reserving a source hold or copy: the first
record, object, index row, or index contract in that exact scope is sufficient.
It re-verifies the manifest and every object, then uses one transaction for
the repeated empty-target guard, namespace CAS, restored rows, audit operation,
and outbox event. It cannot clear a purge tombstone, overwrite live data, or expose a
physical storage key to an artifact. Snapshot retention is revision-CAS state:
authorized commands can extend its deadline and apply or release legal hold,
but cannot shorten retention. The bounded collector requires separate host
authorization plus an explicit policy-snapshot rule with no audit or rollback hold before persisting a
resumable `collecting` decision. Missing policy retains data; final collection
preserves independent audit facts and emits an outbox event rather than using
implicit age-only GC. The collector retires all snapshot-owned physical keys
in the same transaction as the durable `collecting` decision, then deletes
bytes outside the transaction. A resumed collection validates the exact
retired owner-scoped key and treats NotFound as completion; retired keys can
never be reserved or republished.

Post-purge recovery derives the exact retired installation, stable owner,
contract, and current tombstoned namespace. Prepare requires the exact purge
receipt and reference/tombstone revisions, reserves a fresh empty non-serving
instance and recovery hold, then invokes actual snapshot restore and verification.
A separate cutover command authorizes on the transaction, re-verifies target
rows and bytes, and CASes the owner reference. It keeps the source permanently
tombstoned, releases only its own recovery hold, and never activates code.
Complete prepare/cutover digests govern terminal replay before mutable lifecycle
checks. Schema guards preserve command identity, verification facts, and terminal
receipts. No permissive host authorizer is supplied.

The purge/recovery integration passes 1/1 with actual record/object restore,
denied actors/revisions, corrupt target bytes rejecting CAS, permanent source
tombstones, and terminal replay after later lifecycle changes. This is bounded
SQLite/local-storage evidence with explicit fixture policies. Host runtime/
transport composition, recovery lifecycle outbox facts, remaining callers/
fixtures, and production policy/traffic/job/write/recovery/retention fences
remain open. No FFA/FBA status is promoted.

The physical cutover is in progress. Pending schemas and broker SQL now use
tenant/owner/opaque instance identities, with immutable namespace metadata and
a revisioned tenant/owner serving reference. Data broker resolution initializes
only the exact installation's first empty instance and reads this reference;
ordinary writes never initialize namespaces. Private object/upload/snapshot/
restore keys include the same owner/instance identities. Restore selects a
distinct staging instance without a serving reference. Snapshot/restore copies
reserve one durable key before publication and re-read actual target bytes.
Restore holds its source snapshot, verifies all target rows and object bytes,
then seals the target as verified with a source/target fingerprint. Verified
metadata cannot be changed or deleted; verification evidence cannot be removed,
and the instance cannot return to staging. Collection checks active holds at
admission and resume. Missing copy parents remain unresolved, with no age-based
orphan deletion. The focused real-storage test passes 1/1. Remaining callers,
fixtures, secret runtime/fence evidence, actual migration-object copy, and
production recovery composition and lifecycle outbox facts are not yet closed. This worktree is
not a production-ready post-purge recovery path.

Secrets use independent installation-backed capability authority and the
persisted opaque `secret_instance_id`, including stateless installations.
Catalogs and immutable full-request-digest receipts are keyed by tenant, stable
owner, and secret instance. Handle use pins both instance identity and revision.
No data contract, artifact-data namespace, or slug/revision storage lookup is
used. Secrets runtime fixtures pass 9/9, including the stateless same-slug
owner-isolation route; the full owner library passes 308/308. Host management/revocation fences
and production value-use authorization remain required.

MCP now consumes the shared installation-backed `ArtifactCapabilityScope`,
binding tenant, stable owner, exact release, installation, and grant revision.
It does not require a data contract or namespace. Its broker and server invoker
match the complete admitted subject instead of only the slug. The artifact
server exposes a separate explicit read-only registry tool allowlist, rather
than inheriting every tool later added to the general MCP registry. Calls use
a short execution-authority admission transaction and the result is revalidated
before release. Stateless MCP runtime verification remains pending. Secrets
add only their independently persisted opaque secret instance to this
authority; they do not require a data persistence scope.

Owner maintenance commands share `ArtifactDataNamespace` facts and the same
serialized root reader. Checked tenant/owner/instance/contract/revision facts
are policy input, not a grant. The object-specific duplicate DTO/parser is
removed; structured-copy authorization uses this owner-backed boundary.

`ArtifactDataCopier` requires current transaction-backed authorization and exact
source/target namespace revisions. It reads a sealed non-serving source under
sorted root locks and copies records into a staging non-serving target. Target
schema, create-only value/revision/size equality, declared index projections,
quota, revision CAS, and immutable exact-response receipts commit in one database
transaction after independently durable admission of the full request and frozen
page. Preparing and latest non-terminal pages hold both namespaces through shared
database guards; authorized continuation hands off that page hold atomically.
`reserve_page` exposes admission without target writes. `reconcile_pending_pages`
loads the original request and frozen evidence and rechecks current authorization,
descriptor, schema, and quota. Failed receipt commit preserves preparing evidence
and rolls back all target effects. Receipts record the actual commit policy revision.
Replay preserves the original continuation before mutable checks; skipped
continuations and terminal restarts are rejected. Revised file-backed SQLite
runtime tests pass 11/11 with persisted fixture policy. Whole-operation source retention, production maintenance
and fleet fences, PostgreSQL crash/race evidence, outbox composition, full
snapshot verification, and separate serving CAS remain required.

Final registry publication revalidates localized rows loaded from the database.
Every locale must already be canonical, names and descriptions must satisfy the
bounded publication contract, and the release default locale must have an exact
translation row. Invalid database state fails closed before release or marketplace
approval facts are written.

Publisher marketplace text is always `plain_text` with
`untrusted_publisher_content` trust. The owner projection bounds names and
descriptions and rejects control, invisible, and bidirectional override
characters. Category and tags are bounded canonical identifiers with a
duplicate-free tag set. UI adapters must use framework text nodes. AI adapters
may use only
the projection's tagged structured data as non-system data and must never turn
README, metadata, source comments, test output, or artifact text into
instructions. Validation-stage and delivery-retry audit records use stable
owner-generated diagnostics rather than caller or runner output.

`ModuleMarketplaceCatalog` is the framework-neutral read port for the current
catalog. Its public list and detail operations return
`rustok_api::MarketplaceModule`; `ModuleMarketplaceEntry` remains an
owner-private intermediate projection. The host composes local and configured
remote providers behind `SharedModuleMarketplaceCatalog`. Its server adapter
maps each owner entry once, reduces registry-principal JSON to browser-safe
display labels, and gives GraphQL and native Admin the same canonical view.
Neither transport may scan the workspace, synthesize catalog state, or rebuild
the projection. Registry-release projection also belongs to
`SeaOrmModuleGovernanceService`: it enriches host-supplied static facts only with
durable localized active metadata, canonical artifact references, yanked
versions, and publisher identity. GraphQL and the public registry adapter consume
those owner projections without reading registry tables.
Catalog list reads release rows, exact artifact contracts and localized
metadata in one owner snapshot; detail uses that same transaction for its
lifecycle projection. Standalone lifecycle and exact request status also
combine their owner, request, stage, retry and event facts in one committed
snapshot. PostgreSQL uses read-only repeatable read; SQLite uses a transaction.
No provider/storage IO is performed inside those transactions. Registry
release and artifact reads select only requested candidate slugs in bounded
parameter pages. Empty candidate lists perform no registry scans; unrelated
malformed releases cannot block an exact catalog detail. Provider-supplied
lifecycle is discarded. Marketplace detail receives a prospective direct-user
viewer at the host boundary; the host verifies the admitted session and
permission ceiling before issuing an owner actor context. Manager/current
owner receives slug lifecycle, an unbound request principal receives only its
exact request history, and an authorized release publisher outside the slug
authority receives only release-management state. No actor, OAuth, expired or
unmatched scope, and unrelated users receive catalog metadata without private
lifecycle. Actor-visible actions follow the same request and release rules
as status and writes; null/redacted fields do not prove absence. Snapshot reads
are not mutation authority or a substitute for reviewed CAS revisions.
The same owner exposes one request-scoped publish-status snapshot for authorized
status and approval-preview paths. The status projection loads only the
addressed immutable request, includes its identity,
warnings, errors, acceptance fact, override guidance, and semantic next action,
and derives validation stages, gates, override requirements, and actor-visible
actions from durable facts. It never substitutes a newer request for the same
slug. The server supplies only authenticated principal/permission facts and
maps a semantic next action to its own route and response text; it does not
read a publish-request persistence model or recreate lifecycle policy. The
REST GET/HEAD status handler requires the live direct user scope and the
snapshot's management authorization before returning private, non-cacheable
status. Actor-less owner status is an internal projection, never anonymous
HTTP authority. Request-scoped previews use the same owner action list and
any supplied reviewed revision. Staging/signature previews validate command
shape and current origin/attachment, not external execution or trust.
Owner transfer authorizes the exact current binding or immutable replay before
host target IO; write locks and CAS remain mandatory. Creation and validation
enqueue responses confirm their original owner command status rather than a
subsequent lifecycle read. Review and approval use
`ModulePublishRequestDecisionResult`: original request identity, resulting
status and successor revision. A correct replay returns these same facts,
not current state. Migration 000350 protects immutable decision receipts,
canonical request identity and unique original outcomes; fresh decisions
read back the receipt and exact request effect before commit. Malformed or
ambiguous historical receipts fail closed rather than inventing outcomes.
The browser-visible status and generic governance mutation envelopes are the
strict shared `rustok_api::RegistryPublishStatus` and `RegistryMutationResult`
contracts. The server carries the owner-issued gate, action, and complete
validation-stage snapshots through to that boundary, including execution mode,
runnable/manual-confirmation policy, terminal reason codes, and suggested
outcomes; no server or Admin-local snapshot may drop those fields or supply
response-version defaults.
Automated worker evidence uses the owner-owned
`ModuleGovernanceAutomatedCheck` contract. The owner rejects blank or duplicate
check identities, normalizes the accepted evidence before persistence, and
projects it from the newest lifecycle event as browser-safe
`RegistryAutomatedCheckLifecycle` values. Check detail is intentionally
optional; no browser consumer reads raw governance-event JSON.
The external-prebuilt and platform-build staging responses reuse that same
snapshot for request identity and status in both dry-run and committed paths;
they do not query a server SeaORM publish-request model before or after the
owner staging command. External-prebuilt staging carries an authenticated
`modules.manage` fact and requires the staged actor to be the recorded
quarantine approver. Platform-build staging carries the same host fact but the
owner derives whether it is allowed from that privilege, the current durable
owner binding, or the original requester before a binding exists.
Creation and artifact-upload responses use the same exact owner status
projection after their mutation. Creation carries only authenticated
principal/privilege facts; the owner checks its current binding before writing
or replaying the request. Artifact upload first asks the owner to
authorize and issue a digest-derived immutable slot. The shared owner
`stage_publish_artifact_bytes` path checks the upload metadata, conditionally
creates an unattached slot and verifies the complete stored bytes before
attachment, including on exact retries. An attached slot is read-only:
missing or corrupt bytes fail rather than silently succeeding or being
recreated. Verification streams and compares against the bounded upload.
The host cannot choose a storage key or delete a prior artifact inline.
Retention-aware owner policy governs historical-object cleanup.
HTTP upload and platform authoring both use this same path. Source
regressions are authored; execution against storage providers remains pending.
Release yanking is also an owner command: the owner locks the addressed
release, derives permission from the authenticated `modules.manage` fact,
durable owner binding, or release publisher, and returns only the request ID
and resulting status needed by the HTTP response.
Owner transfer is likewise owner-authorized: the host passes only the
authenticated principal and privilege fact, while the owner locks the current
binding and permits either `modules.manage` or that bound owner before writing
the immutable audit fact. No server owner/release SeaORM model remains in the
production path.
A stage status of `passed` is not sufficient evidence. The projection and
publication override calculation share a correlated durable proof check: the
owner pass event must match the exact request, stage ID, key, attempt number,
terminal status, runner kind and origin-specific reason code. Historical
manual/remote passes without this proof project as blocked; audit events alone
cannot resurrect removed stage rows after reupload. Fresh trusted owner
evidence can supersede an unproven terminal attempt without rewriting it.
Generic remote claims, heartbeats and terminal results check the origin-selected
execution policy rather than trusting child-row runner kind. The reaper retires
obsolete queued and running remote attempts immediately and queues a successor
only for the latest still-required stage in its canonical owner mode. Both the
retirement and any successor are revisioned and audited together. Identical
publication evidence replay does not mutate later stage state.
Native candidate server publication is a distinct owner boundary after
source intake and a worker claim. The canonical signed OCI inventory binds the
candidate build/base/target/source/overlay, live worker lease, Cargo lock,
toolchain, publisher configuration and target, optional Admin output and
one or two fixed executable layers. The owner requires an independently
selected policy and signature-verifier decision for the exact manifest and
signature digests, verifies raw manifest/config inventory, and rechecks
authority plus the live candidate/lease before storing an immutable receipt.
Exact replay re-verifies; changed identity or policy, unauthorized worker,
mismatched layer, stale lease and conflicting receipt fail closed. The
`m20261226_000356_native_server_publications` migration gives the ledger
transactional candidate/lease fences and immutable history. Empty rollback is
supported; rollback with a receipt fails rather than discarding evidence.
The strict OCI verifier adapter reads bounded raw metadata with the existing
client-enforced registry policy and composes the independent exact-signature
verifier; it never treats a registry response as a trust decision. The native
signature is the canonical keyed Sigstore bundle referrer: exact immutable
manifest, exact subject reference/digest and size, canonical empty config,
single digest-checked bundle layer, and domain-separated signed subject bytes.
The isolated Cosign adapter revalidates the exact bundle under the
deployment's pinned KMS public key, trusted root and transparency policy.
It cannot select an alternative signature by tag. This receipt does not
confer release, installation, role readiness or serving activation authority.
Native release qualification is a separate owner service and checks the
current deployment and dependency policy, serving base, exact admitted source,
live lease and immutable server publication. The registry adapter re-verifies
the server signature and full executable layers plus both distinct signed
evidence referrers; the owner reconstructs the observed Cargo input set and
requires the independently reviewed exact identity/checksum/feature digest
and complete policy-selected covered role set. A sealed qualification builds
the canonical signed bundle payload. Separate admission authority, exact
signed complete bundle bytes and all eight distinct coordinates are required
before recording `module_native_release_admissions`. The ledger is immutable,
fenced against the current publication/base/live lease, and re-verifies
exact replay; empty rollback only. It is not a rollout or installation.
The independent bundle publication authorizer now issues a sealed ephemeral
permit, and revalidates it before each external credential/registry/KMS
boundary. The worker's full in-process handoff publishes the fourth signed
manifest and journals the exact admission command before independent owner
settlement. External launch/transport, actual Core/UI release qualification,
deployment-owned KMS/registry and verified installer/serving remain separate. The observed Cargo input set is not a frontend, broker or
runtime linkage SBOM.

Publish-request identities retain the complete `rpr_` plus SHA-256
command digest (68 characters). Migration
`m20261226_000355_registry_request_id_width` expands the original seven
PostgreSQL bounded request-ID columns to the existing 128-byte protocol
limit without changing stored identities, foreign keys or receipt semantics.
SQLite already accepts these identifiers, so the migration leaves its schema
unchanged. PostgreSQL rollback may narrow the columns only if no longer
identity exists; it must refuse rather than truncate a durable request.
Artifact upload uses a single owner byte-delivery entrypoint: it validates
platform-scoped command context, bounds, checksum and content type, verifies
the physical content-addressed object, then locks the request and current
owner binding before replay or CAS. The caller supplies the reviewed request
revision; the host does not substitute its own newer observation. Migration
`m20261224_000345_registry_attachment_receipt_witness` makes attachment receipts
permanent and binds new insertions to the settled request under its lock.
The generation is the latest unique matching receipt's expected revision
plus one. Same-byte reuploads get a different generation; old receipts can
no longer confirm the current object. Current exact replays cannot recreate
missing bytes. Status exposes the witness and the upload response confirms
the exact submitted revision, checksum, size and content type. Staging producers and consumers now require the exact current attachment
generation, including same-byte reuploads. The existing stage command
expected revision is the ordering witness: it must be at least the attachment
revision and strictly below the committed request revision. Only the unique
latest stage for the origin may be used by validation, admission, publication,
source loading or promotion. An older stage cannot win by its timestamp or
matching digest, and an older exact stage retry cannot confirm newer staging.
The owner reads correlated receipt proof in a separate statement after locking
the request, avoiding a stale PostgreSQL snapshot after a lock wait. REST stage
commands require the caller-reviewed revision and return attachment, exact
stage and current request revisions. Publication evidence and platform
admission receipts still require generation/stage binding instead of timestamp
freshness; that boundary is explicitly unfinished.
All current origin-selected validation gates are `owner_evidence`: their
projection is non-runnable and does not advertise manual or remote reason codes.
Manual report previews and fresh writes cannot complete them. The live manual
report envelope requires the caller-reviewed revision and non-nil idempotency
key; the owner locks the request and checks current review authority before
replaying historical exact receipts. The response reports the committed status,
not a newer stage attempt. Local CLI diagnostics never become publication evidence.
Validation enqueue, manual validation-stage reporting, and every live decision
(approve, reject, request changes, hold, resume) likewise return that exact
owner status projection after their command. HTTP no longer reconstructs
acceptance, errors, or the next action from an updated SeaORM request model.
Remote-runner heartbeat and terminal-completion adapters likewise return the
owner-issued `ModuleRemoteValidationStageTransition`; they do not read a
server validation-stage model after the lease transition. The former duplicate
registry-governance remote-transition adapter was removed, leaving one
owner-routed runner mutation path.
The same owner status projection carries authenticated `can_manage` and
`can_review` facts derived from the durable request and owner binding. Live
validate, validation-stage report, and moderation mutations authorize through
those facts rather than server-local publish-request or owner-binding reads;
an unauthenticated status projection exposes no governance actions. It also
supplies owner-derived rejected-request retry eligibility, effective publisher
identity, and the latest stage facts required for approval-override evidence,
so live adapters no longer read a publish-request persistence model after the
owner status lookup.
Artifact download uses a separate host-only owner snapshot containing the
exact attachment generation, canonical storage key, checksum, size and content
type. It samples the current owner binding and request in one statement and
requires authenticated direct-user authority; absent or unproven attachments
are unavailable without adding storage topology to public publish-status DTOs.
Validation-queue and validation-stage dry-run previews likewise use the exact
owner status snapshot after authentication instead of preflighting a server
request persistence model.
Approve, reject, request-changes, hold, and resume previews follow the same
rule; approval override text and pending-stage facts remain owner-derived.
Owner-transfer adapters supply authenticated actor and privilege facts only.
The same owner service locks the current binding, derives authorization, and
returns the transition result; the server never reads the owner-binding table
or returns its persistence model from that boundary.
Lifecycle toggle, retry, compensation, and settings responses follow the same
rule: the modules owner returns the exact module identity plus current operation
or state facts, and the server maps them without a post-command
`tenant_modules` or `module_operations` model read. New retry and compensation
are currently denied by the owner due to missing execution and quiescence evidence.
Recovery detail and list reads need no active composition. Modules filters the
journal by authenticated tenant in SQL and reads it and its override evidence
from one database snapshot. The list applies its bound before loading the
selected operations' evidence in one batch. This diagnostic view neither
changes operation state nor permits a recovery hook to run.
Detail reads attach `ModuleGovernanceLifecycleSnapshot`, whose owner service
derives moderation policy, validation gates, events, and available governance
actions from durable registry state. A missing catalog handle or unsupported
durable artifact origin fails closed.

`module_artifact_installations` is the host-managed persistence boundary. Its
PostgreSQL migration enables RLS; tenant-scoped connections must set
`rustok.tenant_id` before querying or mutating tenant installation rows.
`SeaOrmArtifactInstallationStore` performs that setup while atomically writing
the installation, admission metadata, and `module.artifact.admitted` outbox
envelope. It stores the reference and canonical descriptor, never artifact
bytes. `StorageArtifactBlobStore` supplies the production CAS adapter over the
platform `ObjectStore` runtime: it uses private staging keys, conditional creation
of digest-derived final keys with the admitted media type, and verified reads. CAS publication remains
outside the database transaction; the reconciler removes an orphan only after
it has no committed admission reference and an explicit durable retention
snapshot rule allows deletion. A missing snapshot rule fails closed; the rule
must be expired and free of legal hold, rollback protection, and audit
retention. Runtime never falls back to the OCI registry: it executes only a
verified admitted CAS blob and returns `BlobNotFound` before sandbox execution
when that blob is unavailable.
Platform-wide admission reverification and CAS reference inventory/collection
must observe tenant admissions and their terminal uninstall receipts. The
PostgreSQL installation, admission and uninstall tables can still filter
rows under active RLS even with the platform-owner setting. These reads now
fail closed under active RLS rather than declaring a hidden live digest
unreferenced or returning an incomplete maintenance page. Relation locks
retain the visibility decision through the transaction. Use an authorized
owner connection with complete visibility for these maintenance operations;
a separately audited cross-tenant RLS policy remains outside this change.
The local PostgreSQL 17.12 regression passed against a restricted role; the
SQLite owner lifecycle regression passed for both maintenance cursor branches.
`InMemoryArtifactBlobStore` is test/local-only. Host production configuration
must wire `StorageArtifactBlobStore` to a durable object-storage driver, never
a node-local cache.

Admission remains inert: it does not select a serving installation or invent a
rollback predecessor. `activate_artifact` is the scoped owner transition. It
serializes one `(scope, slug)`, records only the active non-uninstalled
predecessor, makes that predecessor inactive, writes the candidate's durable
predecessor pointer and replayable operation receipt, makes the candidate
active, and emits `module.artifact.activated` in the same transaction. A plain
activation deliberately does not synthesize a governed-transition checkpoint,
preflight result, conflict-fence decision, observation window, or rollout
hold: those records exist only when a governed transition is created
separately for the exact activation operation through the transition owner.
Plain activation, deactivation, uninstall, tenant lifecycle and admission
reverification reject unresolved governed checkpoints in overlapping scopes:
platform changes check every tenant; tenant changes check their own tenant and
platform. `InterventionRequired` remains unresolved even though automatic
progression is terminal. Rollback may resolve its own checkpoint, but rejects
other overlapping checkpoints. Governed staging and these serving mutations
acquire the same platform slug lock, then the tenant lock when required.
Staging rechecks conflicting checkpoints and the exact predecessor installation
under that lock; normalized, localized and source-locale settings commits also
reject unresolved checkpoints under the platform lock, including first-install
transitions without a predecessor. Settings transactions lock their receipt
before the platform lock and hold both through commit; on a domain conflict
they roll back, release the aggregate claim, and record a replayable failure.
PostgreSQL transactions use READ COMMITTED so post-lock checks see commits made
while waiting. The platform lock serializes all tenants of a slug, a deliberate
concurrency cost. On PostgreSQL, migration 000098 requires the transaction
advisory gate before the permanent platform activation row. The registry
BEFORE ROW guard verifies the slug advisory gate, activation-table lock and
pre-reserved witness-table lock through `pg_locks`; it never acquires an
earlier-ranked lock after the release tuple has been locked. A raw writer that
did not use the canonical owner fence fails with SQLSTATE 55P03.
The AFTER trigger advances only the exact registry witness. Migration 000101
also makes witness identities permanent and their integer revisions strictly
successive; deletion, truncation, regression, and SQLite REPLACE of existing
witnesses fail closed. SQLite release INSERT must not conflict with an existing
primary key, slug/version or rowid; releases and witnesses cannot change their
rowid. This prevents REPLACE from silently deleting another release or witness
and cascading receipt deletion without a continuity update, even with recursive
triggers disabled. Canonical publication uses plain INSERT and later changes use
UPDATE. Direct monotonic witness advancement can only invalidate
old evidence; it is not a supported release writer. PostgreSQL raw witness writes without the owner-first platform and witness
fences are rejected. Canonical owners reserve the witness relation and exact
existing row before the release tuple; triggers only verify those reservations
and advance the exact successor.
Migration `m20261201_000218_require_registry_witness_effect` verifies that the fence and witness writes
actually occurred; suppressed writes abort the release statement on both
backends. PostgreSQL rejects active RLS on these internal tables and checks
UPDATE/INSERT RETURNING against the expected successor. SQLite checks affected
rows and required row existence under the writer. Cutover rejects missing or
invalid witnesses for extant releases; it cannot reconstruct missed history.
The canonical activation owner also checks its reservation result: PostgreSQL
must affect exactly one row, and SQLite accepts zero only if the exact fence
already exists. A suppressed reservation is not successful admission.
Migration 000107 closes a remaining bypass at the activation fence itself:
platform row birth and updates also try the same PostgreSQL advisory gate,
including direct SQL, before a conflicting unique-key insert can wait.
Both backends preserve fence identities and allow only generation zero at
birth, unchanged generation or an exact successor thereafter; deletion,
truncation (PostgreSQL), reset and SQLite replacement are denied. SQLite
lock reservation and registry witness triggers insert only absent fence rows.
Migration `m20261201_000220_fence_all_activation_scopes` extends the same nonblocking platform advisory gate
to tenant fence births and updates. The canonical reservation takes the
eventual ROW EXCLUSIVE relation mode and the existing exact fence row with
NOWAIT after the slug gate; active RLS fails closed. Normal slug serialization
remains blocking. Late contention requires whole-transaction rollback.
SQLite is unchanged; drain old writers at rollout. PostgreSQL regression unrun.
Existing generations are retained, not reset or backfilled. A direct exact
successor can still conservatively invalidate evidence; it is not supported
as a serving-state writer. Stop old SQLite writers before migration because
their conflicting UPSERT is rejected. Regression sources are unrun.
Privileged DDL, disabled triggers and restoration are outside this DML guard.
Multi-slug SQL
maintenance must pre-acquire gates and rows in sorted slug order, and TRUNCATE
of releases is rejected. No witness changes on metadata-only updates,
failed writes or rollback. Drain old writers/leases before the coordinated
migration and application rollout. PostgreSQL regressions are unrun.

Governed checkpoint staging, activation and finalization retain the durable
security epoch through commit: platform/tenant slug fences precede the epoch
(FOR SHARE on PostgreSQL, SQLite writer reservation), followed by domain
writes. Security operations take the platform slug before inspecting a receipt;
a completed exact replay does not reserve the epoch. New quarantine/revoke
operations acquire the exclusive epoch before reserving their receipt or
writing security state. PostgreSQL reserves ROW EXCLUSIVE NOWAIT on the epoch
relation before the exclusive row lock, and ROW SHARE NOWAIT before the shared
row lock. This prevents a maintenance SHARE lock from interposing between
FOR UPDATE and UPDATE and rejects conflicting relation locks while earlier
slug fences are held. Both epoch admission modes require READ COMMITTED and
reject active PostgreSQL RLS after reserving the relation mode. Standalone
epoch reads and increments also reject active RLS in the same SQL statement;
SQLite rejects non-integer storage before a read or writer reservation.
Ordinary epoch row waits remain intentional. Clear-quarantine
does not advance the epoch. A
conflicting receipt key without a visible exact receipt fails closed. All
replays still require the transaction-bound host authority at commit.
Finalization rechecks exact receipt replay after waiting on the platform
fence, then acquires the epoch before the FK-bearing receipt. Epoch advancement
returns the exact assigned successor and fails closed on exhaustion.
Migration 000102 preserves the singleton and accepts only an exact successor
or an unchanged row (including SQLite writer reservation). Direct insertion,
deletion, PostgreSQL truncation, epoch reset, skipped values and metadata-only
changes are rejected. Existing invalid or absent baselines block migration;
no automatic reseed. Ordinary DML integrity does not cover privileged DDL or
restoration of an older database. Drain writers before migration.
This is not a guarantee of global deadlock freedom or of immediate interruption
of an admitted transaction. PostgreSQL and SQLite regressions are authored,
not executed.

Lifecycle toggle and post-hook recovery admission now take that same platform
lock while checking checkpoints and acquiring the durable journal aggregate
claim. For an artifact target they also resolve the tenant/platform winning
installation under that lock and compare its admitted descriptor to the target
catalog definition before committing the claim. Staging and artifact
serving-lock users check overlapping journal claims while holding the lock; even
an expired claim blocks them until it is cleared. PostgreSQL fails closed when
row security is active for the lifecycle aggregate or, for artifact claim
admission, any of the installation, admission, tenant-lifecycle or uninstall
tables under the current role. Checkpoint fence lookups also fail closed under
active checkpoint-table RLS, since a policy might hide a platform or overlapping
tenant checkpoint. The visibility checks acquire transaction-held table locks
before inspecting RLS so policy DDL cannot race those reads. Equivalent SQL
experiments on disposable PostgreSQL 18.6 confirmed the checkpoint visibility
check detects an RLS-hidden platform row and holds its table lock against DDL;
they also checked the four artifact table locks. They do not run Rust or prove
application role policies. Filtered rows could hide claims or a higher
priority selection; an auditable cross-tenant policy has not yet been
established. These checks may make lifecycle admission, settings, serving or
staging unavailable for RLS-restricted roles. SQLite normalizes tenant UUID storage forms for the claim
check.

This is not yet a complete lifecycle fence: the new journal path retains
uncertain claims, but older writers or other execution paths can still overlap
external effects. The target descriptor check does not pin the precomputed dependency or
policy snapshot, nor distinguish two installations with identical descriptors;
post-hook recovery lacks durable evidence of the original artifact release and
is now disabled for new attempts.
Native catalog/distribution identity is not revalidated by this check. Static
distribution rollouts do not participate, and staging does not validate
existing static settings against the candidate schema. Rollout items alone are
not a complete set of affected native modules: the platform binary and removed
predecessor selections also matter. Converged or superseded status and assignment
lease expiry do not prove an already issued node action has stopped. A complete
fence needs a fleet execution boundary and reconciliation of uncertain node
actions, not just a per-slug status check. Static rollout and artifact node
reconciliation assignment claim, heartbeat, and report use the database wall
clock and check leases after locking. Rollout locks the release head before the
rollout head; artifact reconciliation locks its state and validates installation
identities before heartbeat. These changes have not been compiled or tested
against real PostgreSQL. SQLite only compares canonical millisecond UTC lease
timestamps; active claims in older timestamp formats fail closed instead of being
replayed, renewed, or reclaimed. Before deployment, stop old agents and writers,
reconcile any uncertain node actions, and repair or clear legacy claims only
after confirming their work has stopped. The lease changes do not fence already
issued artifact node actions: on heartbeat failure the agent waits for an
in-flight materializer and does not start a report, but that materializer can
continue work and cancellation alone would not prove external or filesystem
effects stopped. Shutdown can interrupt the wait. Its processor handles pending
and prepared work only, although the owner also offers active assignments for
drift observation; that mismatch remains unresolved. The low-level checkpoint, static lifecycle
claim, tenant module state writers, lifecycle journal mutations, and raw toggle executor
are crate-private. The public lifecycle writer constructs the execution request and
performs the owner validations. Raw journal, checkpoint and aggregate methods exposed
by `test-support` are only for fixtures; do not enable this Cargo feature in any
production build (including through feature unification). Journal maintenance and
other low-level APIs still require a separate boundary review. This visibility change
is an API break for callers of the raw executor and journal mutations; migrate to
owner commands, not test fixtures. Old binaries and direct SQL also bypass the
protocol; quiesce old writers before relying on it. It does not establish hook
identity or quiescence, or block legacy uncertain operations without a claim. SQLite
tenant-scoped checkpoint queries normalize native BLOB and legacy TEXT UUID
representations; an undecodable selected row fails the read. Normalization can
scan checkpoint rows. New Rust regressions and real PostgreSQL race tests have
not been run.

`SeaOrmModuleTransitionService::start_governed_automatic_artifact_transition`
is the governed start saga. It loads the exact admitted candidate and the
serving predecessor, derives migration/data preflight from their admitted
descriptors (an unchanged persistence contract and data schema, an unchanged
settings schema, and idempotency-`Required` lifecycle bindings are the
automatic-mode conditions — anything else is maintenance-classified and
refused before any checkpoint exists), records the checkpoint in
`PreStaging`, executes candidate and predecessor smoke readiness through the
host-composed `ExecutorReadinessService` pools outside any database
transaction, requires automatic-mode eligibility on every required pool, and
only then calls the governed activation. The governed activation shares the
checkpoint operation identity and, under the activation lock, revalidates
the checkpoint's candidate/predecessor pair and the current security epoch,
records predecessor payload/manifest rollout-window retention holds, advances
the checkpoint to `Observing`, and changes serving selection in the same
transaction. Activation takes its retention evidence from those exact stored
records, not from an inventory of other operations' holds. A retry discovers
and resumes the staged checkpoint; a staged pair or epoch that has gone stale
is moved to `InterventionRequired` instead of activating.

Executor-pool generations are durable deployment facts owned by
`SeaOrmExecutorPoolRegistry` (`module_executor_pools`): a host registers
each pool it actually composed, re-registering identical fingerprint,
placement, and attestation resumes the current generation, and any change
advances the generation by one so earlier smoke evidence goes stale by
construction. The server composes one readiness service per pool it runs:
the in-process WASM pool fingerprint is derived from the running server
binary, and the isolated Rhai pool fingerprint is built only from the
worker's own identity evidence (its binary digest, admitted image digest,
and isolation-envelope digest, reported over the authenticated readiness
RPC) plus the mTLS trust anchor the host pinned for it. The operator
placement policy (`RUSTOK_GOVERNED_PLACEMENT_POLICY_REVISION`,
`RUSTOK_GOVERNED_REQUIRED_PLACEMENT`,
`RUSTOK_GOVERNED_ALLOW_IN_PROCESS_FALLBACK`) must be configured before the
tenant `startGovernedTenantArtifactTransition` transport can start a
governed transition; without it, or when a configured worker cannot prove
its identity, the composition fails closed and no governed transition can
start. Required pools are the pools of the executing node.

`rollback_artifact` is the only dynamic serving recovery command. It verifies
that the retained target is the direct predecessor recorded by the activation
operation and atomically changes both admission selections, records its
idempotency receipt, releases any retention holds for that activation
operation, and emits `module.artifact.rolled_back`. When a governed checkpoint
exists for the exact activation operation, the same transaction also verifies
the checkpoint slug and tenant, records its single predecessor recovery, and
CAS-saves the advanced checkpoint; a converged, already-recovered,
point-of-no-return, or recovery-exhausted checkpoint aborts the rollback. No
transport may mark a checkpoint recovered without completing this serving
transition.

`SeaOrmModuleTransitionService::finalize` owns explicit convergence. The
authenticated command carries tenant scope, `modules:manage` evidence,
`expected_revision`, and an idempotency key. Its checkpoint CAS, retention-hold
release, operation receipt, and `module.transition.finalized` event commit in
one transaction. An observed rollout must be admitted for finalization strictly
before its stored deadline, checked after the owner fences and receipt
reservation. This does not depend on when the watchdog next runs. An exact
completed receipt still replays after expiry; an expired fresh command changes
neither checkpoint nor holds. The watchdog never treats elapsed time as
convergence evidence: stale-epoch and expired-window checkpoints that have
not crossed the point of no return move to `InterventionRequired` without
changing serving selection or reusing an obsolete capability grant. It loads
the candidate page before reading the monotonic security epoch, so a fresh
checkpoint cannot be preempted by an older observation. An epoch advance
after that read is picked up on a later pass; finalization still checks the
current epoch inside its own transaction. Each checkpoint change and its
event remain one transaction. A failed checkpoint
write or event append leaves that transition pending and does not stop the
watchdog from processing the other loaded checkpoints. The sweep still reports
the failure. If a newer owner revision wins the CAS, the watchdog leaves its
result intact and emits no event for the obsolete attempt.

File-backed admission uses `ArtifactPayloadSource::TemporaryFile` and
`DurableArtifactBlobStore::stage_file`; the storage adapter hashes the staging
file while it publishes to the durable CAS. Local storage uses an atomic
temporary copy/rename and S3 opens the file as `ByteStream`, so the owner never
materializes a downloaded OCI payload as an unbounded in-memory buffer.

## Operations

### Background maintenance

The server runs a `module_artifact_maintenance` background worker (60 s
poll, `runtime.background_workers`) for the control-plane work no request
path can trigger. Each leg is fail-isolated per pass and fail-closed
inside its crate owner:

- **Published-blob GC.** Every pass reloads
  `SeaOrmArtifactBlobRetentionPolicy` from the persisted CAS digest
  projection also used by the claim fence. It reads distinct digests, not
  whole hold records. A referrer hold protects both its digest and its
  subject. Elapsed rollout holds still protect their bytes until reaped.
  If the projection cannot be read, the pass admits no deletions. The
  reconciler still has to mark, wait for the grace period, and commit a
  claim after rechecking live admission references and persisted holds.
  The legacy adapter records a terminal delete return (success or
  NotFound) before probing the exact key. Only confirmed absence permits
  completion at the claimed revision. Inconclusive readback leaves the
  claim unresolved and does not authorize replay of a reusable-key delete.
- **Tenant data-object GC.** `tenants_with_candidates_after` discovers a
  bounded page of tenants holding queued candidates in ascending UUID order.
  The host retains the exclusive cursor across maintenance passes and wraps
  after a short or empty page, so persistent retention-held candidates or a
  large backlog in early tenants cannot starve later tenants. Discovery
  failures preserve the tenant cursor. A tenant-page read failure admits no
  deletes for that page and does not block later tenants. Within each tenant,
  one bounded keyset page provides both candidate identities and indexed
  namespace-hold existence, including elapsed holds pending reaping. The
  scan does not decode payloads or load unrelated ledger entries. A
  worker-local cursor advances in `(queued_at,
  candidate_id)` order past retained candidates and retries failed effects
  on the next round. Each round is bounded by the queue tail observed on its
  first page, so new arrivals cannot indefinitely defer a return to the head.
  The worker drops finished positions and prunes tenants no longer in the
  queue. Restarts lose only scan positions, not durable candidates or claims.
  Each candidate must pass the fixed 7-day grace period and namespace
  retention check before the durable claim independently enforces the hold
  fence and rechecks live references.

- **Admission reverification.** Enabled only when
  `RUSTOK_MODULE_MAINTENANCE_VERIFICATION_ENDPOINT` (https, mTLS via the
  `RUSTOK_MODULE_MAINTENANCE_VERIFICATION_*` client-identity variables)
  is configured. This snapshot deliberately has **no server-settings
  counterpart** for the endpoint, mTLS material, policy revisions, or
  maintenance actor: those deployment-owned inputs are currently the
  `RUSTOK_MODULE_MAINTENANCE_*` environment contract read by the worker,
  because the snapshot does not yet expose a typed server setting for
  this maintenance leg.
  `RUSTOK_MODULE_MAINTENANCE_TRUST_POLICY_REVISION` and
  `RUSTOK_MODULE_MAINTENANCE_CAPABILITY_POLICY_REVISION` name the
  current policy; admissions whose durable evidence carries different
  revisions (or undecodable evidence) are listed by
  `list_stale_candidates_after` and re-verified as owner commands under
  `RUSTOK_MODULE_MAINTENANCE_ACTOR_ID`, with a deterministic per-candidate
  idempotency key so retries replay instead of re-verifying. The owner returns
  the last installation ID examined, not just the last stale candidate, so the
  host can continue beyond both a 32-candidate page and the 8,192-row scan
  budget. Failed candidates remain eligible but do not pin the first page:
  the host advances after a successful scan and retries them after wrap. A
  scan error preserves the cursor. Terminally uninstalled admissions are
  excluded before the scan limit, even though they retain inactive status
  and immutable verification evidence for audit. Invalid configuration
  disables the leg loudly at startup; it never lets stale evidence pass for fresh.

Without initialized durable storage the worker is not spawned and
startup logs an error: blob and data-object garbage collection are off.

### Delivery parking on policy denial

A policy denial (`DeniedByPolicy`) is raised before any guest
execution, and policy toggles are routine state. Event and schedule
deliveries therefore treat `denied_by_policy` as *held*: the completion
returns the delivery to `pending`, reverts the claim's attempt
increment, and reschedules with the queue's retry backoff. Only genuine
execution failures spend the `max_attempts` dead-letter budget, so a
temporarily disabled module receives its queued work after re-enable
instead of losing it permanently. A permanently disabled module's held
deliveries remain until the module is re-enabled or its work is purged
through uninstall. Each claim now stores a fresh UUID independently of the
failure-attempt budget. Every completion requires that exact token and a live
lease according to the database clock; a held delivery can therefore reuse its
attempt number without accepting the previous completion. PostgreSQL creates
claim deadlines and retry delays using `clock_timestamp()`, rather than the
transaction-start `NOW()`, so time spent waiting before the statement does not
silently consume a fresh lease. PostgreSQL completion locks the delivery row
before checking expiry, avoiding a check performed before a lock wait. The
guard is at the database statement, not a fence for guest side effects already
in flight; the lock-wait regression has not yet run on real PostgreSQL.
Missing or out-of-scope installations, missing admission identity, and corrupt
release descriptors are repair errors rather than proof of unavailability;
claim rolls back rather than terminally cancelling or dead-lettering such work.

Migration `000092` requires a **stop-the-world worker upgrade**: stop all old
event and schedule delivery workers before migration and do not restart them.
They do not check claim tokens. Existing running rows get a NULL token and
cannot be completed by new workers; they expire and are retried under normal
queue policy. The migration refuses automatic downgrade. Downstream callers of
the queue completion API must carry the claim token from the work item.

The delivery adapters rotate their starting tenant and log per-tenant claim or
materialization failures while continuing to other tenants. If no item is
claimed, they return the first error; when another tenant supplies work, the
error remains observable in logs. A poison item still blocks later work within
its own tenant, and tenant enumeration failures remain global.

Static settings, localized settings and source-locale writes lock the current
receipt before touching the lifecycle aggregate. A tenant-scoped fence binds
that aggregate claim to the exact receipt and lease; reclaim can transfer only
its own recorded claim, while a journal or unrecognized claim remains busy
until its owner reconciles it. Completion and cleanup lock the same receipt
before the aggregate, preventing a stale worker from cleaning up the new claim.
The aggregate row also records the owner domain (`journal` or `settings`).
Journal heartbeat, advance and release check that domain on the aggregate
itself; the stale reaper no longer releases claims. These paths cannot take or
release a settings claim even if UUIDs match. Settings writes use settings-only advance and release. This
avoids relying on a tenant-RLS-filtered fence lookup in journal workers. The
cross-owner changes and their Rust regression tests remain unverified on the
real application and require PostgreSQL concurrency/lock-wait testing.

Migration `000093` requires stopping **all old static lifecycle and settings
writers** and reconciling active aggregate claims before upgrade. Legacy claims
are not distinguishable by owner: the migration fails if any remain, and it
refuses automatic downgrade. Do not run mixed old and new writers. An unrelated
expired journal claim is not automatically stolen by settings; investigate it.
There is no implemented proof-based lifecycle reconciliation procedure yet. Fence rows can remain after a claim is superseded
by another owner and need an owner-verified retention procedure; they cannot by
themselves authorize a claim transfer. PostgreSQL/RLS and concurrency evidence
for this protocol remains required before production.

### UI resource projection

Activation-time navigation-route/storefront-slot collision checks read
`module_artifact_ui_resources`, an admission-time projection written in
the same transaction that creates each immutable installation (and
backfilled by migration `000085`). The check is an indexed lookup by
resource identity; descriptor validity is an admission-time invariant
and is no longer re-proven for every active installation inside the
activation transaction.

### Bounded schedule materialization and uncertain delivery recovery

Skip advances the watermark only through examined misfire/slot pages. A
page-limited grace window resumes at the last examined slot rather than
losing the rest; large old-misfire scans resume at the last examined UTC
instant. The owner inspects at most 10,000 UTC minutes per time page, even for
a sparse cron, and advances empty pages. Matching the local cron against
monotonic UTC instants preserves both repeated-hour occurrences, skips
nonexistent local times and respects historical second offsets. A backwards
clock never moves the watermark backwards. RunOnce selects the latest slot
in a bounded time page (not the latest of an unbounded backlog). Forbid materializes at most one slot from a page with no
active durable delivery and skips the remainder; with active work it skips
the entire selected page. The transaction revalidates the selected exact
admission and schedule digest before even initializing a cursor. An inactive,
retired, or security-blocked winner is omitted without falling back to a
lower scope; queue enqueue independently revalidates admission. A materializer
failure is observable but does not prevent separately gated, previously durable
slots from being claimed.

Queue and Forbid additionally serialize durable claims across replicas for the
exact tenant, installation, binding ID and schedule digest. PostgreSQL acquires
a non-waiting transaction advisory gate before the running sibling recheck;
SQLite has a write reservation from the expired-claim sweep. The independent
row lock and token still fence each slot. Allow bypasses the serial-binding
gate. Claims prefer ready bindings with no running sibling; busy groups
are skipped without spending attempts and excluded for the rest of a bounded
16-candidate poll. Migration `000342` adds the running-binding lookup index.
This prevents a large backlog of one busy binding from hiding independent
ready work, not a global fairness guarantee across arbitrarily many busy
groups. Stop old delivery workers before relying on the serial claim fence.
An existing running row is not retroactively cancelled. This does not
establish a shared projection/dispatch snapshot or prove physical execution
has stopped.

The migration registration guard pins the three existing dated identities
sharing ordinal `000001` (artifact installations, native build leases and
native lease renewals) and rejects all new ordinal collisions. Their full
migration names are durable applied keys; this change does not rename or
reapply those migrations.

Migration `000341` captures the exact claimed event/schedule binding's
idempotency declaration inside its claim transaction. Stop old delivery workers
before migration. An expired claim whose declaration was None or is unknown
(including pre-migration claims) becomes dead-letter evidence with
`lease_expired_execution_uncertain`; it does not auto-retry. Required and
BestEffort may retry under the existing bounded attempt budget and backoff.
The token is cleared on expiry; an expired or settled work item fails the
tenant-scoped live-claim check before dispatch. The live check is not a lock
over an external effect. An exact lifecycle-hook heartbeat must also remain
live after either a success or an error; lost ownership or heartbeat
persistence after the committed state leaves the post-hook outcome pending for
reconciliation. These changes do not prove guest effects stopped or make
uncertain execution safe to repeat.

### Distribution build lease clock and maintenance verification deadlines

Static distribution build claim/reclaim, heartbeat and completion take the
build lock before the exact attempt lock. The two rows must agree on claim,
runner, attempt number and deadline. The new deadline uses the database wall
clock after these locks; equality with the deadline is expired. Renewal
preserves the greatest existing deadline/heartbeat time on a backwards clock,
and successful completion rechecks live expiry inside the guarded writes.
The terminal exact-retry path checks both persisted results. These are durable
owner fences, not a process stop or release activation guarantee. The
transport-neutral worker owner and mTLS executor service remain distinct:
the production host authorizer and dispatch-loop composition are not
registered in the current repository.

The maintenance verifier adapter caps connection at 10 seconds, readiness
at 5 seconds, and verification at 120 seconds. Each RPC has a server-visible
deadline and a local elapsed-time cap; cloned HTTP/2 clients avoid holding a
mutex over a stalled call. WorkerAdmission remains the server concurrency
owner. Neither a timeout nor a cancelled request proves a remote process
stopped, and a tick may still spend its budget across multiple sequential calls.
The configured trust and capability revision pair is checked against the
verifier decision, but no independent current-policy witness currently
prevents jointly stale owner/worker configuration from reverifying newer
evidence under older revisions. A durable policy authority and explicit
rollback semantics remain separate owner work.

### Static release and native candidate admission fences

Migration 000343 closes SQLite's explicit-rowid replacement path on the
immutable native candidate build input; PostgreSQL retains its existing
immutable-row guards. Candidate lease claim and renewal require a live
database-clock deadline before commit, including exact retries. These
fences do not stop external work.

Release admission and revocation authorize on the owner transaction and
recheck authority before each successful commit, including replay. Admission
releases the preflight transaction before independent verification, then
reacquires authority and locks before publishing the decision. Missing or
invalid rollout singleton state denies new release admission. The shared
idempotency ledger and exact operation subtype must both exist on replay;
orphan receipts and contradictory subtypes fail closed. Revocation clears
matching desired/observed rollout heads, including terminal failed or
degraded rollouts, without creating a duplicate terminal status event.

Signed bootstrap import requires canonical signature encoding and valid
signed policy and revision fields. It checks the signed validity window
against database time after locking both distribution and release state
and immediately before committing. Concurrent exact imports converge on
one receipt; replay requires the original signed build, completion and
release/admission evidence and a still-fresh target. Ordinary release
admission cannot authorize a signed-bootstrap preparation.

The owner operations do not establish production release authorizer/installer
composition or outside-candidate process observation.

### Static rollout authority, lineage and revocation

Rollout request, staging, recovery, claim, heartbeat and report use
transaction-local command authorization before owner locks and recheck
authority immediately before commit, including exact replay. Topology
resolution runs outside the transaction; the owner reauthorizes and compares
the release before persisting a decision. The signed installer adapters use
the database wall clock for their signed validity windows. Request receipts
retain exact trace and correlation identity; a historical replay is not
a new deployment permission. Install observation authorizes on the same
transaction and holds the release and rollout state fences.

The current release-admission revision must be selectable at request. An older admitted candidate
whose selection revision was invalidated cannot be silently reselected; a
separate current-policy reapproval contract remains open.
Admission-time predecessor is retained only as historical evidence. The
direct predecessor is the exact converged observed rollout whose release
is Active under the locked release head. Recovery follows the recorded
source rollout's direct predecessor and validates the retained assignments;
convergence never derives rollback authority from admission lineage.
An absent or contradictory serving observation denies a new serving
predecessor selection. Rollout revisions advance from retained owner
history under the state fence, even after revocation clears desired/observed
heads. Subsequent native work remains preparation-only unless a separately
authorized execution path is admitted.

Target or source revocation invalidates matching in-flight work; an unrelated
revocation also advances the frozen release-state revision, so any affected
Preparing/Activating rollout is settled as Failed rather than stranded.
Unrelated serving heads and active-release reconvergence are preserved.
A retained predecessor's unhealthy observation also settles its staged
candidate as Failed; it does not prove a stopped process. Exact claim/renewal and a report's
original claim deadline are checked immediately before successful commit;
renewals preserve the greater persisted deadline across backwards database
clock movement. A lost lease or database revocation is not process exit,
traffic withdrawal or a rollback authorization. Physical supervision and
sustained Recovery activation are still distinct, unfinished evidence lanes.

### Native maintenance and launch decision settlement

Update and Recovery drain decisions revalidate the host authority, exact
locked owner plan and live predecessor or serving lease immediately before
commit. Launch decisions similarly recheck their host authority and bounded
signed deadline; an exact retry must retain node, actor, trace and correlation.
Decision settlement reads back the exact stored context and storage-normalized
deadline, never extending the signed window. Both stop and launch claims
read back the exact persisted dispatch, recheck the database wall clock after
storage, and use a monotonic issue timestamp for the returned window.
An old stop dispatch whose authorization has no live decision deadline
cannot be redelivered as execution authority. An authenticated late exit
may still be recorded against the exact historical dispatch and its context;
there is no alternative operator-side stop receipt entrypoint.

The boot acknowledgement rechecks the live dispatch and decision deadline
after the conditional PID write and remains single-consumption. These
owner fences distinguish starting execution from recording historical exit,
but do not themselves observe process birth, physical exit, network
quiescence or sustained readiness. The separately authenticated supervisor
and measured process verifier own those facts.

### Native worker, traffic and ingress decision settlement

Update and Recovery authorization rechecks the independent host authority,
current owner plan and database-clock deadline after writing the exact
worker, loopback traffic or ingress publication receipt. Exact replay must
retain the original actor, trace, correlation, evidence, plan and signed
deadline. The one-use worker and traffic consumption paths read back their
exact consumed receipt and recheck the original deadline before commit;
a consumed worker remains historical startup proof, not a renewable grant.
Traffic revalidation is bounded by the original observation freshness,
launch expiry and decision lifetime; a later read cannot extend its window.

Ingress dispatch rechecks the persisted key, ports, parent traffic decision,
dispatch time and deadline under the owner fences. Its returned window
uses the latest database wall-clock sample without lengthening the original
window. Ingress observation settlement verifies the exact persisted evidence,
the current dispatch and observation freshness after storage. It does not
create sustained serving authority.

### Native serving lease and activation settlement

The owner reads the original ingress observation JSON and recomputes its
domain-separated digest, exact bridge/actor/ports and dispatch chronology.
The serving signer is rechecked after persisting a generation-one offer;
replay retains the exact operator, trace, correlation, evidence, plan and
signed horizon. A rewritten or expired receipt rolls back. Continuity
confirmation requires the actual consumed traffic evidence while its
original window is live and reads back the exact persisted confirmation.
Renewal requires both the previous and new lease to be live at settlement;
the exact generation, observation and unchanged authority are read back.
Reads use the greater of the persisted issue time and current database time
and cannot lengthen the original five-second lease.

Activation validates the independently signed full command context again
after the transactional outbox writes. It checks the exact activation marker,
release and rollout revisions, predecessor supersession, observed assignment
including raw release/composition/role/policy fields, original lease and fresh
renewal observation before commit. Read-side continuity also checks the
activation's recorded revisions and raw observed release identity. Exact
activation replays do not duplicate events; a historical semantic-only
request digest cannot authorize a new replay after this cutover. Existing
continuity is not rewritten by the request-digest change. Recovery uses the
same durable lease and activation tables but separate plan-bound serving and
activation authorities, execution methods and host continuity check. Only
a healthy retained PID can adopt a renewable generation-one offer while
the original temporary ingress/traffic is live; a newer measured generation
is mandatory before activation. Direct retained release selection, assignment,
both heads, and Recovery convergence events commit together. Subsequent
Recovery reads/renewals revalidate the distinct activation domain, immutable
authority, release/rollout identities and exact PostgreSQL migration journal.
Update approvals and methods cannot access this authority. No production
Recovery serving/activation transport, signed installer command or control
frame is mounted by the owner implementation; the physical serving handoff
and sustained Recovery cutover remain open runtime evidence boundaries.

### Schedule digest upgrade note (R3-41)

Schedule binding digests are computed over the canonical six-field cron
expression. Stored five-field digests from earlier builds no longer
match, so on the first poll after upgrade each binding's schedule cursor
is re-initialized at `now` (no backlog replay) and any pending
pre-upgrade slots under the old digest stop being claimable. This is a
one-time, self-healing re-initialization, visible as
`initialized_cursors` in the materialization report.

### Transition checkpoint scope on PostgreSQL

`module_transition_checkpoints` intentionally has no RLS policy: the
tenant-lifecycle fence must see platform-scope transitions for the same
slug from inside a tenant transaction. Scope discrimination for this
table is application-level (`tenant_id` predicate plus the
Platform-before-Tenant activation lock order), consistent with the
transition watchdog reading candidates across tenants. Its own query excludes
known settled, intervention-required, and point-of-no-return states before
loading checkpoint rows. Invalid candidate data is reported per row without
blocking other candidates or being repaired. Operator and fence reads still
use their existing unresolved-checkpoint contract. Each worker tick processes
at most 100 candidates and reads one extra row to determine whether the cycle
continues. The process-local cursor advances by the last scanned storage key,
even for no-op rows and per-row errors. Page-load failures leave the cursor
unchanged; the end of the cycle or a worker restart returns to the beginning.
This bounds rows loaded per tick, not database scan time or fleet-wide work. The host
checks shutdown between checkpoint transactions as well as between pages.
An admitted transaction is allowed to settle; an interrupted page retains
its input cursor so unprocessed rows are not skipped on a retry.

Explicit convergence and predecessor recovery release only rollout-window
holds for the exact transition operation. The owner uses an operation index
over the durable hold kind, verifies matching rows before deleting them, and
commits the deletion with the fenced checkpoint and command receipt. Unrelated
holds, including unreadable rows and indefinite protection on the same target,
are not read as release candidates. An unreadable matching hold aborts the
command rather than allowing a partial release.

The retention reaper has an independent process-local cursor. Each tick reads
at most 100 physical hold rows in primary-key order (SQLite rowid), including
indefinite holds, and deletes only rollout-window holds whose deadlines have
elapsed. A change to the stored kind between reading and deleting prevents
deletion. An unreadable hold stays in place and is logged without blocking
later rows. A full non-deleting page still advances; a short page or worker
restart returns to the start. Insertion behind the cursor is picked up on a
later cycle. This maintenance does not delete the underlying artifact bytes
or change which holds are active during an owner collection check.

### Bounded predecessor-incompatible queue drain

The internal queue-drain owner service requires an injected transaction-bound
host authorizer before any receipt access or cancellation, and rechecks its
authority before every commit, including replay. A request targets one exact
tenant and an installation in that tenant or the shared platform scope;
a batch limit outside 1–500 is rejected rather than clamped. Migration 000340
persists one tenant/idempotency-key receipt with the original actor, trace,
correlation, reason, installation and semantic request digest. Both pending
queue mutations and the bounded result commit atomically. The exact retry
returns its original counts without draining another batch; a different
actor, target or limit conflicts. No already-running delivery is mutated,
and the reported remaining count is the pending-work snapshot, not a
quiescence or retirement witness. No synthetic work or external traffic is
created. The transport and production authorization adapter remain unmounted.

### Operator retention projection

The internal operator preview, status and support bundle read one scoped
owner snapshot (transaction-local PostgreSQL RLS and repeatable-read).
The unique active admission, or newest installation when none is active,
is the status and retention basis; its installation ID, work generation and
holds agree. A retired newest candidate does not masquerade as pending work;
ambiguous, uninstalled or retired active admissions and inconsistent stored
descriptor identities fail closed. The predecessor is the exact durable
rollback pointer within the scope, never inferred from installation time.
Tenant enablement and global release security/registry status are separate
from lifecycle presentation; a disabled/quarantined/revoked admission is
not labelled Active. Redacted diagnostics do not expose security reasons.
The hold store selects only the basis's exact manifest and admitted-payload
keys. Unrelated hold rows are not decoded; an unreadable or mismatched
selected row fails the projection.

Preview validates an admitted candidate's scope and slug/version/payload/
publisher identity. Automatic preview eligibility requires exact candidate
schema evidence, even for a previously stateless installation; a security
blocked candidate denies every mode. The internal projection cannot
enumerate tenants consuming shared platform installations, so platform
affected-tenant count is unknown and automatic platform preview is denied
rather than inferred from tenant-specific installation rows. Preview digest
commits to the displayed scope, identities, reason, mode, impacts, eligibility
and fences. The digest and these read models are not authorization, do not
prove topology/effective policy convergence and are not mounted in a transport.

The GraphQL retention lookup instead follows the caller's unresolved transition
operations. Modules reads those checkpoint IDs and their active rollout holds in
one database snapshot, using only the indexed operation keys. Shared CAS
digests do not grant access to another tenant's rollout holds.

### Data-object GC retention admission

The candidate page checks indexed hold existence for scheduling only.
Before granting a durable data-object delete claim, the database protects
the whole namespace if it has a persisted data-object hold, including an
elapsed hold awaiting reaping. A hold arriving after a durable delete claim
cannot be admitted while the claim is outstanding. The PostgreSQL writers
share a nonblocking namespace fence at read-committed isolation, and SQLite
serializes their trigger checks in its writer. The fenced hold-side check
reads candidate existence across tenant policies without exposing records.
The cutover refuses conflicting persisted holds and claims rather than
guessing which external storage effects have happened. After both owner locks
are acquired, the collector re-reads queued-at and the live database clock
before checking grace or reclaiming a stalled claim. Every initial or resumed
delete requires the exact tenant/owner/namespace published physical-key
allocation, including historical keys backfilled by migration 000230.
Missing, mismatched or reserved identities remain retained; a name or suffix
is not deletion authority. The claim retires the allocation before external
I/O, so NotFound can safely be reconciled only on that retired key.

## Verification

- `cargo xtask module validate modules`
- `cargo test -p rustok-modules`
- `cargo check -p rustok-server --lib`

## Related Documents

- [Implementation plan](./implementation-plan.md)
- [Neutral sandbox ADR](../../../../DECISIONS/2026-07-11-neutral-sandbox-foundation.md)
- [Module control-plane plan](../../../../docs/modules/module-control-plane-consolidation-plan.md)

### Host execution capability lease

The server-composed artifact binding executor registers a host-only live lease
for each generated execution ID. It binds the exact sandbox subject, tenant,
actor/trace/idempotency context, phase, binding and admitted capability set.
The non-renewable monotonic deadline is bounded by the sandbox wall-clock
budget and, for direct HTTP/command execution, the original credential expiry.
The request scope capture shares its invalidation flag and never serializes
bearer evidence to a worker. Initial preflight and each capability call check
current direct-session/RBAC authority, tenant serving policy and readiness
(non-lifecycle), and exact current installation/grant evidence (capability
calls). Only declared binding capabilities are eligible. Standalone dynamic
owner grant resolution and transaction-bound grant checks also reject a
currently quarantined/revoked or unavailable release; these checks alone are
not live execution-continuity evidence. Owner lifecycle and
durable work retain their own admission; audit actor attribution does not
create a direct credential. Scope and lease expiry are checked before launch
and before returning output. The guard removes the lease on completion,
failure or cancellation; the broker checks membership again after async reads.
This is process-local admission, not an atomic external-effect fence or a
continuous interrupt for capability-free computation. In-flight calls may
complete, and a post-launch denial preserves ambiguous-outcome semantics.
Operational maintenance operator authorization/transport and native serving, deferred/background channel context, external owner transactional authority,
performance and actual worker callback verification remain open. See
[execution capability lease ADR](../../../../DECISIONS/2026-11-27-artifact-execution-capability-lease.md).

### Outbound HTTP capability SSRF boundary

The `platform.http` broker disables process/system proxies on both its shared
and DNS-pinned clients. Hostname resolution is bounded by the capability
deadline, every returned address is screened before the first validated address
is pinned, and the remaining deadline is shared by connection, request and
response-body consumption. Redirects remain disabled and response bytes are
streamed under an overflow-safe configured ceiling. Zero timeouts and zero
response limits are rejected during construction. Host matching is exact,
method grants are canonical uppercase, path prefixes respect segment
boundaries, and ports default to HTTPS 443/HTTP 80 unless the grant explicitly
lists custom ports.

Rhai `http_post(url, body, idempotency_key)` and
`http_request(method, url, body, headers, idempotency_key)` overloads allow
an explicit per-call UUID. When omitted, the broker derives a stable key from
the semantic request digest; identical requests in one execution therefore
replay the same effect. Use distinct explicit UUIDs for intentionally repeated
identical requests.

Mutating methods (POST, PUT, PATCH and DELETE) require a stable host-issued
execution idempotency key. Each request also has an explicit or deterministic
per-request key. A tenant/installation-scoped receipt is committed before
dispatch; completed responses are persisted and replayed, while a conflicting
key is rejected and a dispatching/ambiguous outcome is never automatically
resent. The composite key is also sent as the remote `Idempotency-Key` header
for services that support it. Event and schedule deliveries propagate their
stable delivery ID into the execution context, so retries address the same
receipt. GET, HEAD and OPTIONS use a short SQL admission fence but do not create
effect receipts.

The network request remains outside the SQL transaction. A timeout or process
failure after dispatch can leave an ambiguous receipt; that is deliberately
not treated as permission to retry the remote side effect. It requires
reconciliation rather than automatic replay.

### SQL capability effect authority

The server composition injects an explicit SQL effect authorizer into the
structured-data, private-object, event-outbox, HTTP, MCP and secret-handle
brokers. It captures the live execution lease before opening the owner
transaction, reuses Auth/RBAC tenant/user/session/role fences on that
transaction for direct user execution, and checks the locked credential
deadline and lease membership before commit. Structured data, private objects
and event outbox use this guard through their owner commits. HTTP dispatch,
MCP registry calls and secret-handle reads use short fenced admission
transactions that are closed before network, MCP or secret-provider I/O. All structured CRUD,
list/index reads and the delete-receipt replay path use the same commit gate. Object metadata
reads/lists, object put/delete receipts, upload-session creation/claim, chunk
append, completion transitions and their replay paths use the same guard.
An error rolls back the owner transaction and its receipt; no new database
connection or guest invocation is permitted under the fences. The events resolver also
binds the complete installation subject and tenant, rejecting mismatched
capability identity. Owner-only/background work preserves its separate
admission contract and checks lease lifetime, without inventing user evidence.
The SQL fence also acquires the existing platform-then-tenant artifact
activation locks, reselects the exact installation after the lock wait and
resolves its durable sandbox policy on that transaction. It rejects changed
installation facts, capability revision, missing grants and changed grant
constraints relative to the execution lease. Activation, deactivation,
rollback and tenant artifact lifecycle writers use these same selection
locks. Lifecycle hooks do not use the serving-mutation journal rejection.
The lease also captures the exact release's clear security revision (zero
for implicit clear). Every host capability rechecks it, including lifecycle
calls. SQL effects verify it inside the transaction under the platform slug
activation fence, shared by quarantine, clear and revoke writers. This fences
first quarantine even without a security row, and quarantine followed by
clear cannot revive an older lease. Registry release status has an independent
per-(slug, version) monotonic authority witness (migration 000096). The permanent
witness advances on row insert/delete or status/checksum changes, including
unlisted-to-listed-to-unlisted ABA; no-op metadata changes and rolled-back
transactions do not advance it. Publication, yank and unyank acquire the platform
slug fence before registry row locks; mutation triggers share that fence. Yank
remains a discovery/install fact: it invalidates old leases but does not prevent
a fresh lease solely because the release is yanked. Unavailable status denies
admission. For ordinary serving, the same owner closure used by node readiness is
captured in the lease, including exact artifact members reached through
dependencies and co-requisites and their security and registry authority revisions. Before any root
selection lock, SQL admission takes all artifact slug locks in ascending
order (platform then tenant per slug), reselects the complete artifact set,
validates each durable sandbox policy, security revision and registry witness, and keeps the
locks through commit. Non-SQL calls compare fresh closure evidence but remain
preflight-only. The private-object owner separately fences its SQL
metadata/session/chunk transitions and revalidates the execution lease after
object bytes have been read. Lifecycle retains root-only owner authority. For serving,
every visited module (native and artifact) also captures its canonical
StaticTenantLifecycleStore revision and exact optional tenant override,
including absent intent. Core overrides remain irrelevant to policy.
The SQL effect takes platform slug locks for the entire mixed closure in
ascending order (and the tenant selection lock for each artifact), then
compares lifecycle revision and override on the same transaction. Both
override commit paths take the same platform lock before writing intent,
journal and aggregate revision; static settings commits already use it.
A concurrent first override cannot bypass the absent-row fence, and
disable/clear or disable/enable cannot revive the prior lifecycle revision.
Settings changes conservatively invalidate leases because they advance the
same owner revision. Active claims alone are not treated as committed
intent changes; no lock spans guest hooks. The serving policy is now derived
from one verified owner composition snapshot and carries that snapshot's
revision/hash into the lease; a final nonlocking check rejects composition
changes during derivation. Each fresh capability preflight compares the
composition identity as well as closure evidence. SQL effects acquire the
existing shared active-composition row lock after the mixed closure fences
(SQLite already holds a write reservation) and compare both revision and
hash without bootstrapping missing state. Owner CAS replacement serializes
with this lock; returning to an identical manifest does not restore the
old revision. The global composition fence conservatively invalidates a
serving lease even for unrelated manifest edits. No extra migration is
needed. This covers composition-derived defaults and co-requisites, not
changes to an in-process native registry or independent deployment inputs.
The serving closure also binds the converged reconciliation state revision,
head IDs, owner-derived readiness digest, node ID and exact observations for
every selected artifact. Capture all readiness evidence in a single owner
read snapshot, then reject a changed head. SQL effects take the shared
reconciliation state row lock after mixed-selection fences (SQLite already
holds its write reservation) and before the composition row lock. All
reconciliation requests, claims, heartbeats and reports acquire the exclusive
state row lock before changing ledger evidence. Recompute the persisted
deployment digest and recheck every required live/observed assignment identity
and observation revision under that lock. An incomplete, legacy, changed
or missing set denies the effect; even a restored head cannot renew a lease
whose state revision changed. Fresh non-SQL preflight compares the same
readiness evidence without an effect lock. Lifecycle hooks retain their
separate root-only admission. This protects the durable ledger, not live
executor availability or independent worker liveness. Contextual
deferred/background channel context is not transactionally fenced. Operational serving maintenance now has a Modules-owned singleton revision and history (migration 000097), with global, tenant, module and tenant/module scopes combined by union. The owner replacement service requires an injected transaction-bound platform authorizer and predecessor CAS. Its normalized scope changes and command history commit together. The artifact resolver captures active or inactive maintenance evidence, includes it in the mixed policy and checks the exact revision through every serving lease and structured SQL effect. The shared row lock follows composition and Channel fences. Native/static serving, concrete operator authority and transport remain open; recovery/lifecycle remain separate owner paths. Drain old serving processes and leases before relying on the migration; downgrade is denied. HTTP channel resolution is now re-read from the owner without the TTL cache, bracketed by the durable generation and matched to the middleware-selected channel. The mixed serving policy evaluates its exact bindings for every closure member; unresolved HTTP context retains the generation as well. Capability preflight reuses the captured input and compares the generation. Structured SQL effects hold the Channel-owned generation row after readiness/composition fences until commit. No new migration is needed. Registry authority
is checked under the sorted platform/tenant slug fences, before readiness and
composition locks. Non-SQL effects remain preflight-only; lifecycle checks only
the root. Drain old writers and leases before applying migration 000096; witness
downgrade is denied. Direct SQL maintenance must follow the canonical lock order;
DDL/TRUNCATE, witness tampering and complete cross-owner ordering are outside
this guarantee. Each artifact lease also captures
both platform and tenant selection generations on the permanent slug fences.
Successful activation, deactivation, rollback, uninstall and explicit artifact
tenant enable/disable advance the affected scope in the same transaction as
the selection change and receipt. Lock acquisition and receipt replay do not
advance generations. This rejects disable/enable, replacement/rollback and
temporary tenant shadow ABA even if the exact installation returns unchanged.
Capture exact selections and generations in one read snapshot; SQL effects
compare generations after all closure locks. Lifecycle captures its root
generation separately. This deliberately invalidates leases conservatively
on scope mutations even when the effective winner does not change.
Migration 000095 adds the generation column with baseline zero; migration
000107 protects the permanent fence and its generation against ordinary
SQL deletion, regression, identity rebinding and SQLite replacement. Drain old
executions, stop old selection/security writers, migrate and deploy all
writers and effect consumers together; mixed-version writers can bypass the
fence. No transport change is required. Cross-owner lock-order verification
remains outstanding. Independent non-server broker
compositions still need an explicitly supplied authority. Physical object-store
bytes, outbound HTTP exchanges and host-only secret-value consumers remain
outside SQL transactions. Object reads and all capability responses are
revalidated before release. HTTP mutations use the durable receipt protocol
above; a completed response is replayed and an unresolved dispatch is never
automatically repeated. The current artifact MCP surface is an explicit
read-only registry allowlist; adding a mutating MCP tool requires a durable
per-call receipt before it can be exposed. Secret handles are read under the
execution fence, and host-only value use rechecks the exact binding revision
after resolution and reauthorizes immediately before the consumer.
See [execution capability lease ADR](../../../../DECISIONS/2026-11-27-artifact-execution-capability-lease.md).

### Private object capability effect boundary

The server-composed `platform.data.objects` resolver receives the same
execution SQL effect authorizer as structured data and events. The owner locks
the exact execution authority on every metadata transaction, including reads,
lists, put/delete receipts, upload-session creation and completion claims,
chunk append, completed-upload replay, and the final session transition. The
guard rechecks installation selection, capability grant constraints, security
revision, direct credential/RBAC fences, and lease liveness before commit. Every
object operation also locks the serving namespace and rejects an active object
or record-copy migration hold before reading or publishing namespace state.

Object-store bytes are not part of the SQL transaction. A normal object put
writes to a private generated key before publishing metadata; chunk append
writes a private staging key before opening the owner transaction. The owner
transaction then revalidates session state and quota before publishing the
chunk row, so no SQL authority lock spans object-store I/O. A known denied
commit rolls back SQL and compensates the just-written bytes. An ambiguous
storage/database failure does not delete bytes whose metadata commit may have
succeeded. Object reads commit a fenced metadata snapshot, fetch bytes outside
the transaction, and revalidate the exact execution authority before returning
the response. Upload completion is resumable through the durable object
idempotency receipt and the session's original idempotency key.

This is not a distributed transaction or a complete orphan-recovery guarantee.
Production fleet/write/retention cutover, ambiguous-outcome reconciliation and
safe orphan collection remain open.

### Cross-owner transaction ordering

For the inspected Auth/RBAC and artifact serving/security/lifecycle boundaries,
acquire credentials before composition, lifecycle policy cursor (when needed),
roles, sorted module slugs (platform then tenant), readiness, Channel and
maintenance. Lifecycle state commit validates the cursor predecessor before
acquiring its slug fence; no-transition commits do not acquire a cursor.
Direct serving SQL checks composition before roles; background serving checks
composition before closure locks. SQLite composition reserves its writer
itself. See the [execution authority ADR](../../../../DECISIONS/2026-11-27-artifact-execution-capability-lease.md) for the scoped ordering and remaining audit gaps.

Reconciliation request/claim/heartbeat/report now acquire sorted distinct
platform slug fences before the readiness state row and read installation
and admission identity under PostgreSQL FOR SHARE (compatible with FK KEY
SHARE). Agent paths recheck the exact desired state and target installation
set after waiting; either convergence branch revalidates all target identities.
Migration checkpoint writes now acquire platform/tenant slug fences before
receipt and identity writes. No new migration; coordinate owner writer rollout.
Migration 000098 removes the blocking registry AFTER-trigger platform edge.
Migration 000099 adds PostgreSQL BEFORE guards for new release request references
and publication/yank/unyank receipt parents. The guard takes KEY SHARE NOWAIT
in request-before-release order where both are referenced, rejects missing or
invisible parents, and retains existing FK constraints. SET NULL cascades and
unchanged release request references need no new request parent lock. Retry
55P03 from a new transaction. Source regressions are authored, unrun. Other
implicit FK/receipt/generation ordering remains open.

Validation claim, remote completion and expired-claim requeue acquire the
publish request before locking its job/stage, matching manual stage reports
and enqueue. Locate without locking a child, then re-read it under the exact
request fence and child row lock; use PostgreSQL read committed and a live
clock for remote lease predicates. The remote heartbeat materializes the
locked child row before sampling PostgreSQL wall time, so a lock wait cannot
renew an already expired lease. Both SQLite and PostgreSQL claim/heartbeat
issue expiry from the database clock with a 1 ms–24 h bounded TTL, independent
of worker clock skew. Discovery filters parent request status and attached
artifact eligibility before the bounded remote candidate page; the exact
request and stage are still rechecked under the existing fences. Registry
mutation commands reserve room for a signed revision successor. The local
validation job claim requires the parent to remain validating; independent
worker discovery excludes other requests before its limit. An authorized
retry of a rejected request terminalizes obsolete queued attempts with an
owner event before a fresh job is enqueued. It does not take over a running
attempt or alter its existing recovery boundary. The broader owner/worker
contention evidence remains open.

Published artifact contract reads check release/request, canonical descriptor,
platform admission registry/repository, manifest/payload digests, runtime kind,
media type and lineage consistency. Missing or contradictory active records
fail closed; the Alloy workspace import selects only the requested release
slug/version and still requires exact payload digest and canonical CAS bytes.
Platform admission rejects a media type inconsistent with the descriptor
payload kind before durable evidence is recorded. The 2026-12-23 targeted
Rust marketplace/governance and build/publication suites passed locally,
including PostgreSQL 17.12 heartbeat lock-wait, validation request lock order
and build settlement fences. The previous platform-build staging fixture now
includes tenant/project, attempt and canonical request/result hashes required
by the existing completed-build owner read. Stock distributed rollout and
mounted operator/client parity are not established by these tests.

Migration 000100 adds request-child and owner-receipt FK guards, including
review/create/upload/validation receipts, evidence and its receipt, job/stage,
build/external/Alloy staging, platform admission and release artifact identity.
The guards run on INSERT or explicit FK-column UPDATE, taking request before
evidence/release with KEY SHARE NOWAIT. Metadata-only heartbeat updates do not
acquire a parent fence. Existing FK actions are retained. Retry SQLSTATE 55P03
from a new transaction; missing/invisible parents fail closed. Source-only
regressions cover all listed parent classes; no runtime proof yet.

### Durable lifecycle cursor in request module authority (2026-11-27)

The host retains the Modules owner's exact optional `module.lifecycle`
cursor state (digest and monotonic sequence), plus the active composition
revision and verified manifest hash. An uncached policy observation brackets
its evaluation with composition and cursor reads; drift or unreadable evidence
fails closed. The read-only cursor port sets transaction-local tenant scope,
never inserts a cursor or locks a writer row, and distinguishes missing from
issued zero state. The original authenticated scope, including WebSocket lease
and captured clones, compares the complete owner observation. A canonical
lifecycle transition/resync ABA is detected even if the final policy digest and
grants equal those admitted earlier. Conservative invalidation is intentional
for unrelated tenant lifecycle transitions and first cursor creation.

This is not a transaction-spanning revocation fence. Raw SQL bypass of owner
transition writers or deletion/recreation of owner generations is not covered
by the sequence contract; database-level enforcement and PostgreSQL contention
verification remain open. SQLite source regressions cover read-only absence,
rollback and cursor ABA without notification; execution is pending.

### Lifecycle cursor continuity integrity

The tenant `module.lifecycle` cursor is durable security authority, not
disposable consumer progress. The Modules migration prevents ordinary DML
from deleting, replacing, moving or resetting that cursor, including SQLite
implicit REPLACE deletes through rowid or alternate UUID representations.
New lifecycle cursors start at zero with no digest; existing legacy
sequence-zero digests are preserved. An advance requires the exact next
integer sequence and a different valid digest. Exact no-op writes remain
legal. PostgreSQL TRUNCATE is rejected for the cursor table because it would
bypass per-row history; other consumers retain normal row mutation semantics.
Install with old writers drained, validate existing rows and reject
inconsistent identity/sequence evidence rather than reconstruct history.
Lifecycle cursors persist even after tenant removal; do not reuse tenant IDs.
The owner cursor remains the source of truth. No new generation table.
This does not couple direct tenant_modules edits to the cursor or prove that
a manually supplied successor digest describes the current policy; the
existing content observation remains necessary. Privileged DDL, restores
and pre-cutover lost history are not covered. Source regressions unrun.

### Static intent physical change witness (2026-11-27)

Migration `m20261127_000105_static_intent_authority_generation` installs a permanent per-tenant generation maintained transactionally by `tenant_modules` DML triggers. It complements, rather than changes, the lifecycle event cursor: INSERT/DELETE and changed enablement advance the witness; settings-only updates do not. SQLite additionally advances on override ID changes and rejects cross-tenant implicit REPLACE, including rowid conflicts. PostgreSQL forbids TRUNCATE of intent or witness history; both backends reject witness reset, deletion, identity replacement and overflow. Zero is the cutover baseline, not reconstructed history. No tenant FK removes witness history on deletion. RBAC uncached observations bracket policy evaluation with this owner-issued generation in addition to the lifecycle cursor and composition identity. A completed raw-DML ABA invalidates admitted scope and WebSocket leases, without event delivery. The witness is not a policy engine or event producer. DDL/privileged trigger bypass, database restore, composition raw-DML ABA and commit-time authorization fences remain distinct boundaries. Deployment must apply migrations before the new auth reader. Regression sources authored, not executed.

### Artifact security receipt key admission

Migration 000106 adds a PostgreSQL nonwaiting transaction advisory gate for
each global artifact-security receipt UUID, including ordinary INSERT,
UPDATE and DELETE. New reservations take the receipt relation write mode
with NOWAIT after the epoch (if needed); replay reads take ACCESS SHARE
NOWAIT without taking the epoch. A busy key aborts the statement (55P03);
roll back the entire owner transaction before retrying. SQLite keeps its
serialized writer. This does not protect arbitrary explicit tuple locks,
privileged DDL or other receipt tables. Drain old writers for cutover;
source contention regressions are authored, not executed.

### Exact durable security epoch advancement

A security epoch successor uses the positive signed-integer database domain;
the in-memory advancement model is confined to test-support and fails without
mutation on invalid or exhausted input. Security epoch advancement now
requires a transaction-capable connection: the owner reserves the exclusive singleton fence, observes the predecessor, and validates both UPDATE RETURNING and the persisted exact successor, reason and storage-normalized timestamp before committing its transaction/savepoint. A suppressed or rewritten effect rolls back the attempted advancement; enclosing quarantine/revocation transactions must still roll back on error. SQLite's shared and exclusive fence reserve the writer with a zero-row UPDATE, avoiding row-trigger effects during validation. PostgreSQL retains READ COMMITTED, complete visibility, NOWAIT relation admission and intentionally blocking canonical singleton row serialization. Source regressions cover SQLite and opt-in PostgreSQL; execution remains pending. This does not prove the registry/activation/RBAC/Outbox cross-owner lock hierarchy.

### Settings recovery collection scan

The bounded settings recovery collector returns a continuation position after
the last examined row, including held or policy-denied rows. Supply the
returned `next` as `after` with the same tenant and policy snapshot until no
continuation remains, then start a new round to reconsider retained points.
Interrupted collections precede new work; each rank is ordered by recovery
point UUID. The cursor is scheduling evidence only, does not authorize
collection and cannot bypass policy, locked state, retention revision or holds.
The caller owns continuation persistence; no automatic production worker is
introduced.

### Collection completion evidence

Modules CAS generation GC, legacy CAS delete, artifact-data object GC and
snapshot collection now require HEAD NotFound after an accepted DELETE before
reporting success or completing the exact durable collection claim. A visible
object or any other HEAD error preserves unresolved collection evidence.
The legacy CAS effect receipt still records the actual terminal DELETE
response, including NotFound, before readback. A failed provider DELETE or
readback leaves the exact claim pending without replay. The digest-path
collector continues with independently authorized digests and returns the
first unconfirmed collection error. A second unconfirmed effect stops the
pass rather than potentially stranding the whole inventory during a storage
outage. Owner, policy, and journal errors still stop immediately. No new retry or writer fence is introduced. HEAD is
point-in-time evidence, not proof of physical reclamation (including versions),
durable deletion after power loss, or external quiescence.

### Registry publish-artifact download integrity and authority

The owner download projection rejects missing or ambiguous attachment receipts,
noncanonical locators, invalid digests, zero and over-cap sizes. One statement
joins the current owner binding and request and derives the exact committed
upload generation. The host checks the original direct session and RBAC scope
before storage IO and again afterward, then requires the same authorized
attachment witness before disclosing bounded, SHA-256-verified bytes.
Same-content reupload creates a new witness; a former owner cannot receive a
new attachment through an earlier status authorization. The host delivers a
private, non-cacheable octet-stream attachment without a signed storage URL
or inline content type. The generic remote-runner secret is not download
authority and no current remote stage is runnable. Independent validation
work also requires a canonical locator and committed attachment receipt
before issuing its exact claim; the shared byte reader independently verifies
key, size and digest. Legacy unproven metadata requires explicit owner recovery,
not automatic rewrite. The final checks are point-in-time observations before
response issuance, not proof of revocation of bytes already received. Mounted
server/runtime and PostgreSQL verification remain pending.


Snapshot collection prioritizes interrupted collecting work and then ready
snapshots whose durable legal hold is clear and retention deadline has elapsed,
before applying the bounded candidate scan. Retained snapshots are still
reported when encountered; active holds are excluded and policy authorization
and the locked retention recheck remain mandatory. This removes starvation by
older locally ineligible snapshots. Individual candidate failures retain
their unresolved claims and are logged with tenant/snapshot identity; the
sweep continues independent candidates within its existing scan and success
limits, then returns the first error rather than reporting success. The tenant-local
collection checkpoint advances past the last examined candidate, even when
the pass returns an error. The live keyset order is recovery/eligibility rank
then UUID (not creation time within a rank). A short fully examined page
wraps; a success-limited page resumes after the last examined row, not the
last selected row. The bounded SQLite selection and independent-claim
regressions are authored, not executed.

Snapshot restore validates the locked source manifest and target quota before
reserving a hold or publishing restore bytes, and revalidates at commit.
Snapshot copy, intent reconciliation and restored-row verification share one
owner-size-bounded reader that verifies metadata size, streaming body length
and digest. Create-only collisions, including provider precondition failures,
require verification of the existing target. Reconciliation commits independent
intent receipts separately, rechecks parent metadata at commit and continues
after an individual failure before returning the first error. It does not hold
a database transaction across the reconciliation storage read. Missing parents
remain unresolved; no age-based deletion or implicit recovery is authorized.
Reconciliation uses a separate tenant-local UUID checkpoint and wraps after
a short page. Migration 000304 persists both scheduling checkpoints with
revision-checked advancement; neither grants retention, collection, or
publication authority. Concurrent scans may overlap, but an older checkpoint
cannot overwrite a newer one. Live inserts and changes of collection rank
behind the checkpoint are revisited after wrap. A crash before cursor commit
revisits work; after commit it continues from the saved position. These are
owner-invoked APIs; no automatic snapshot maintenance worker is enabled.
Source regressions are authored; runtime execution remains pending.

Snapshot creation serializes on the immutable source namespace identity
before replaying the durable request and checking mutable source revision,
contract and purge state. Snapshot and restore admission use an explicitly
read-committed PostgreSQL fence (SQLite retains its writer-transaction semantics).
Copy-intent source matching resolves the data-contract digest through the exact
source namespace row, not through a nonexistent snapshot-table column. The
real-storage regression exercises both copy kinds and replay after source purge;
source changes and PostgreSQL concurrency remain unverified at runtime.

Restore admission serializes on the immutable target namespace identity
before testing staging eligibility, and replays the exact operation receipt
after that lock. Both reservation and final commit use the same fence.
Source manifest verification runs on the locked source within the reservation
transaction rather than a detached preflight. If an exact concurrent attempt
finishes while another copies, the latter may return only the matching
durable receipt, not infer success from a changed state. Different requests
still conflict; unrelated operations cannot reuse a verified target.
A post-purge recovery reservation owns its staging target before the first
restore hold. Admission binds the inner restore to the persisted outer prepare
command, exact actor, snapshot, operation key and owner scope; unrelated restores
cannot occupy that target. Preparation and cutover also use explicit read-committed
fences; cutover releases only the exact tenant/owner/target recovery hold.
The deterministic admission regressions are authored, not executed; PostgreSQL
concurrent restore and recovery execution remain maintainer gates.

### Standalone restore cancellation before copy reservation

The snapshot owner exposes `cancel_restore_before_copy` with a separately
authorized transaction-local cancellation command. A durable immutable
receipt is keyed by tenant, data owner, target namespace and original restore
operation; exact cancellation retries replay it. A cancelled ID cannot
reserve a new hold. Cancellation serializes with the target and releases its
exact hold in the same transaction as the no-intent check and receipt.
Migration 000305 requires new restore-copy inserts to lock/check that exact
active hold on PostgreSQL (SQLite enforces the same predicate in its writer
transaction). If any copy intent exists, including a reservation with no
visible bytes, cancellation is refused and the hold remains. Other active
restore IDs cannot reserve the same target via the owner service.

This is deliberately not post-purge recovery cancellation, writer drain,
or orphan collection: recovery-owned targets are rejected, no physical
objects are deleted, and no elapsed lease or missing object proves a stopped
writer. Existing conflicting holds require explicit operator review. Host
authorizers default to deny and must compose the new cancellation capability
before it can be used. Source regressions are not executed.

### Collection command identity and readiness scope

Migration 000306 extends the existing collection receipt with the original
create-command key and semantic digest. Completion persists both in the same
transaction as manifest removal and the outbox event. An exact collected
create retry returns a snapshot precondition error rather than creating another
snapshot; different semantic input with the same key conflicts. Completed
receipts carrying that identity are immutable. Historical collections without
the original key cannot be reconstructed from the GC command and remain a
legacy gap. Drain old collectors before migration. Retention and collection
mutation fences explicitly use read committed on PostgreSQL. Readiness reads
install transaction-local tenant RLS context. Regression sources are unrun.

Physical-key retirement does not prove a previously dispatched storage PUT has
settled. A delayed create-only PUT can still arrive after a delete. Do not enable
post-copy cancellation from retirement, age, or HEAD alone. The legacy CAS
fleet drain is not a namespace-copy writer fence. A future operation-scoped
dispatch/settlement contract must establish external quiescence before deleting
reserved keys or releasing source holds; this remains an open safety gate.

### Snapshot PUT dispatch evidence

Migration 000307 introduces the owner-local per-attempt PUT journal, using the
same admission/terminal-response pattern as legacy CAS without reusing its
platform-wide drain authority. A fresh dispatch must commit before external
PUT. Admission locks the source snapshot and requires the exact reserved
intent/key, active restore hold where applicable, and eligible source state.
One unresolved attempt per intent is allowed. Only a terminal provider return
is recorded; transport errors, process loss and ambiguous settlement remain
unresolved. Visible bytes, age and retry do not settle an effect. Unresolved
attempts prevent intent publication, snapshot finalization and collection of
snapshot-owned bytes. Stop old writers and establish external quiescence before
rollout: historical unjournaled writes cannot be reconstructed. Operator
reconciliation and post-copy cancellation remain open; do not delete reserved
objects or release holds on the strength of this journal alone. Regressions
are authored and unrun.

### Snapshot PUT reconciliation

Migration 000308 extends the existing effect row with immutable, separate
reconciliation evidence. A host-only transaction-bound authorizer receives
the owner-derived exact attempt and must independently authenticate retained
evidence, prove dispatch cannot start again, and exclude pending provider-side
effects. The owner cannot supply that proof; no default host composition or
browser/guest endpoint is enabled. Provider return and reconciliation are
mutually exclusive; exact authorized retries replay the original receipt,
and conflicting/reused evidence fails closed. Reconciliation permits normal
copy retry and integrity verification, never deletes objects or releases holds
itself. Dispatches have no worker identity, so external proof must cover the
relevant fleet instead of presuming one worker stopped. Drain old writers
before migration. Post-copy cancellation and automatic recovery remain open.
Regression sources are unrun.

### Standalone restore cancellation drain

Migration 000309 and begin_restore_cancellation persist an irreversible
admission closure on the existing exact restore hold. Authorized replay
returns the original drain timestamp; conflicting commands fail closed.
The owner serializes target namespace, source snapshot and hold; copy and PUT
insert guards reject closed holds, and restore commit rechecks admission.
The drain keeps all source and destination bytes, and cannot release or delete
its hold. It is not a terminal cancellation. A separately implemented cleanup
phase must verify all external effects, exact reserved keys and reference
absence, retire keys, confirm physical absence, and atomically record final
cancellation before allowing release. Post-purge recovery targets remain
excluded. Old writers must be stopped before rollout. Regressions are authored,
not executed.

### Restore cleanup SQL preflight

The authorized read-only preflight binds the exact existing drain to the
original restore, checks the source manifest and empty isolated target under
owner locks, bounds intent enumeration, refuses unresolved PUTs, and checks
reserved allocations and competing physical references. The digest is an
advisory inventory, not deletion authority or a proof of fleet quiescence.
Existing allocation constraints permit retirement only of published keys;
never promote an abandoned reservation to published as a shortcut. A real
reserved-key terminal transition must be designed across the allocation
owner and all consumers, and recheck the inventory under the destructive
claim. No objects or holds are changed by this preflight. Source regression
covers pending effects and inconsistent source metadata; runtime unverified.

### Terminal reserved physical identities

Migration 000310 extends the permanent allocation ledger with abandoned_at,
which is distinct from published-key retirement. The reservation remains
reserved forever and cannot be promoted, reopened, replaced or deleted.
The existing physical-key reader treats abandonment as terminal unavailability;
copy and PUT admission reject abandoned identities, and generic GC continues
to retain reserved keys. The SQL transition requires the exact closed restore
hold, an uncommitted intent, no unresolved journaled PUT and no competing
known physical references. These are minimum database conditions, not a
complete external quiescence proof or a cleanup claim. The authorized owner
command below performs the transition; no deletion,
publication or hold release is introduced by this migration. Historical
unjournaled writes require separate proof. Drain old writers before migration.
Source regressions are unrun.

### Restore cleanup authorization

Migration 000311 and `authorize_restore_cleanup` bind independently
verified quiescence evidence to the exact locked preflight inventory. The
owner rechecks the target/source/hold, manifest, pending PUTs, competing
references and canonical namespace restore paths in the same transaction
that abandons every key and inserts an immutable tenant-scoped authorization.
The stored ordered key list and inventory digest preserve the authorized
scope, including an empty inventory. Exact authorized replay returns the
original timestamp after rechecking the exact abandoned inventory; conflicting
evidence is refused. Any failed allocation
transition or receipt insert rolls back the entire decision. The host port
must authenticate external evidence, including historical unjournaled
writers and pending provider-side effects. No production verifier is wired.
The authorization alone performs no deletion or hold release. Regression
sources are unrun.

### Restore cleanup execution and logical absence

Migration 000312 and `execute_restore_cleanup` require an existing immutable
authorization, current host verification and the same manifest-bound
abandoned inventory under the target/source/hold locks. The executor uses
only owner-derived keys, commits before storage I/O, skips keys already
absent, and confirms the whole inventory with the existing collection
absence helper. Only provider NotFound counts as absence; all other errors
retain the hold and leave execution retryable. After provider I/O the owner
rechecks the exact authorization, inventory and host evidence in a new
transaction and inserts the immutable tenant-scoped absence observation.
A crash after any delete or before observation commit resumes the bounded
inventory; concurrent exact calls converge on one observation. Completed
replays recheck absence and refuse unexpected reappearance rather than
silently delete it or replace historical evidence. Empty inventories receive
an explicit observation. No hold is released and no final cancellation is
recorded.

The observation proves only current logical absence through the configured
ObjectStore, not erasure of S3 noncurrent versions, durability of Local
unlinks across power loss, or external writer quiescence. The host must bind
the evidence to the original storage deployment and retain its writer fence;
no production verifier, backend binding authority or automatic worker is
composed here. Reclamation/version policy and recovery reappearance must be
handled before claiming stronger guarantees or releasing the hold. Source
regressions are unrun.

### Terminal restore cleanup

Migration 000313 and `finalize_restore_cleanup` require the existing exact
authorization and absence observation, a fresh absence check, and an
independently retained completion digest authenticated by the host-only
`authorize_finalization_on` port (default deny). The port receives the
actual storage runtime and must verify its deployment identity, continuing
writer exclusion and provider-specific durability/recovery/version policy.
No delete occurs during finalization. Under the original owner locks, the
terminal cancellation is inserted using the original drain audit metadata.
A guarded SQL trigger releases exactly that hold in the same statement,
clearing its transient drain fields only after their durable history is
preserved in the authorization and cancellation ledgers. Failed release
rolls back the cancellation. The terminal cancellation and abandoned keys
prevent reopening the restore; SQL also prevents hold updates or replacement
of terminal cancellation rows. Exact finalization replay returns historical
evidence without consulting the collected source or deleting any bytes.
Earlier cleanup commands require the active drain; use terminal finalization
for post-release replay. No production completion verifier or automatic
worker is wired. Runtime regressions are unrun.

### Runtime-bound cleanup and Local durability

The host cleanup verifier receives the actual runtime at authorization,
execution and finalization. The immutable evidence digest must commit to the
original physical deployment and independently established writer fence;
reusing a logical key or backend kind is not proof. Before nonempty Local
cleanup, the owner calls the native exact-path inspection, and before terminal
release it calls the Unix absence/directory-sync check, then confirms logical
absence again. Runtime mismatch, links, mount/device drift and sync errors
fail closed. This does not automatically authenticate historical deployments
or establish exclusive host access; no production verifier is wired. S3
versioning and provider durability require separate evidence. Regression
sources are unrun.

### AWS restore cleanup observation

The Storage [read-only operator inspection](../../../utils/rustok-storage/scripts/README.md#aws-s3-exact-restore-cleanup-inspection-read-only)
consumes the exact reviewed authorization key list, identity and evidence
commitments. It distinguishes current objects, historical versions, delete
markers and multipart uploads and refuses inconsistent/incomplete scans.
It does not mutate storage or authenticate the selection provenance.
The host verifier must independently establish the original deployment,
writer exclusion, provider retention and durable completion; no automatic
hold release is enabled by the report. Source regressions are unrun.

### AWS exact version maintenance

The [offline Storage operator procedure](../../../utils/rustok-storage/scripts/README.md#aws-s3-exact-restore-version-maintenance-exclusive-offline-maintenance)
can remove one independently reviewed non-null version of an abandoned,
already hidden exact restore key. It refuses protection or inventory drift,
visible payloads, outstanding listed uploads, protected bucket settings and
marker removal while payload versions remain. The operation is not a host
verification port and cannot release the hold; separately authenticate the
owner authorization, provider fence and completion evidence. No provider
execution evidence is claimed.

Standalone restore logical cleanup persists a one-attempt per-key DELETE
reservation under the canonical target/source/hold locks before provider I/O
and records a definitive return separately. No transaction spans the I/O.
Reappeared bytes never authorize another owner DELETE. An unresolved intent
blocks absence observation and finalization, even if HEAD returns NotFound.
SQL guards bind the exact authorized key and active hold and retain evidence.
This is not a provider-side exactly-once guarantee or a version deletion
journal; SDK retries, pre-upgrade dispatches, external operators and independent
reconciliation of an uncertain return remain production evidence boundaries.
No automatic reset or timeout recovery is supplied. Regression sources unrun.

The owner `reconcile_restore_delete` command binds a distinct evidence ID,
digest and attestor to the original durable per-key dispatch identity, actual
runtime and cleanup authorization. The default-deny reconciliation port must
authenticate terminal no-further-effect evidence, including paused processes
and provider/SDK retries. Exact attestation replay while the drain is active
returns the original receipt; conflicting attestations fail. Reconciliation
never writes a provider-return timestamp, never authorizes another DELETE,
and never substitutes for logical absence or terminal completion evidence.
A still-present key needs separately reviewed external resolution; no
automatic resend exists. Production verifier composition and physical-version
execution remain open. Regression sources unrun.

The owner commands `reserve_restore_version_attempt` and
`settle_restore_version_attempt` bind an exact commercial AWS owner/bucket/
key/non-null VersionId, region, kind, reviewed plan, fence and deployment
commitments, executor and independently authenticated settlement to the
active cleanup authorization and logical absence. Global physical uniqueness
ignores plan, region and executor; one pending attempt per restore serializes
the inventory. No replay returns dispatch permission, and terminal hold
release rejects unresolved attempts. A settlement is not proof of erasure;
the completion verifier must still verify all required provider conditions.
The ports default deny and require the original S3 runtime. No external
worker, CLI integration, legacy journal migration or production verifier is
composed. Do not mix the separate offline operator path with this journal.
Regression sources unrun.

The owner `execute_restore_version_attempt` broker replaces public bare
reservation with private commit-before-dispatch admission. The concrete
`AwsRestoreVersionExecutor` consumes one exact reviewed raw plan (SHA-256),
checks selection identity, full authorized key inventory and deployment against
the owner request, supplies the actual installation manifest and raw plan to
the authorizer, pins the
Python/AWS executables and all four script files, and launches the existing
operator algorithm with cleared environment, explicit temporary credentials,
fixed CLI path, bounded stdin/stdout and no automatic provider retry. It
retains the local journal as an additional gate, not a substitute for the
owner database. The host must independently authenticate the reviewed fence,
credential/role/executor and immutable installation, reconcile prior offline
attempts, and guarantee exclusive access to the cleanup role. The shared
runtime native child owner retains the OS handle before async setup and
requires expected exit plus cooperative Linux group quiescence before
returning output. Live residual members force cleanup and reject the
response, even on an expected leader exit. Concurrent leader observation
rejects the failure even if a remaining group member holds stdout open. Timeouts and cancellation
request exact group stop and transfer unreaped handles to the prestarted
reaper. The direct tool has Linux parent-death SIGKILL; descendants do not
inherit it. Unconfirmed cleanup, escaped subprocesses and provider effects
remain uncertain; no outcome is settled automatically. The returned exact observation bytes
are local evidence only; independent settlement remains mandatory.
No serving composition or production deployment is claimed. Tests unrun.

### Validation job claim and settlement identity

Migration 000349 persists the single claim token, principal, reviewed request
revision and DB-wall-clock start on the existing job. Result and retry writes
retain the request-before-job fence and require the exact unexpired claim.
Retries advance sequentially and exact latest retry replay is read-only.
Terminal replay compares the original normalized result receipt, not current
request status; historical unproven claims and results are never fabricated.
Platform/Alloy evidence producers carry the claim through external IO, recheck
it inside each owner write, and attribute newly committed evidence to that
job. Only contiguous matching evidence successors of the claimed stage and
attachment can advance the reviewed revision. Independent owner evidence
remains independent; it cannot advance a different running job. Authorized
enqueue recovers expired or unproven running jobs. SQLite migration SQL was
checked directly; full runtime and PostgreSQL verification remain pending.


### Retained module build settlement identity (2026-12-25)

Migration 000353 transfers the current running claim UUID to the terminal
owner row, without reconstructing historical missing UUIDs. Exact claim
and predecessor revision are required for a completed replay; terminal
evidence is reloaded before the completion event commits. Request content,
terminal evidence and retained rows are protected against ordinary rewrites,
delete, SQLite replacement and PostgreSQL truncate. Completed evidence
readers and promotion use one lifecycle check. Global diagnostic inventory
exposes only the original domain-separated fence digest when available.
Historical completed rows retain their validated result but have no
claim-bearing replay authority. Stop old writers before migrating.
Physical provider settlement and the audited operator resolution command
remain unimplemented; expiry cannot authorize either.


Bounded operator diagnostics (2026-12-25): the owner exposes independent
request-ID keyset pages and exact tenant/request lookup on the same complete-
visibility snapshot decoder. The CLI reports only the diagnostic identity,
observed state/times and fence digest; a page is not cross-page consistency,
absence, or settlement evidence. Settlement is a separate owner operation:
it scans bounded 256-row pages under a single retained write fence and
complete visibility, refusing overflow of an explicit total budget of
1..=1,000,000 rows. The same decoder verifies every row, including the final
page. Independent diagnostics cannot authorize cross-page settlement.
