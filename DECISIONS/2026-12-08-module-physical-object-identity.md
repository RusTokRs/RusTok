# Modules physical object identity

- Date: 2026-12-08
- Decision status: Accepted
- Implementation status: In progress
- Owners: rustok-modules
- Extends: [Direct object-store runtime and owner-local lifecycle](./2026-07-22-direct-object-store-runtime-owner-local-lifecycle.md)
- Supersedes: None
- Superseded by: None

## Context

A database GC claim revision does not fence an already dispatched object-store
delete. A reused physical key can make an old worker delete newly published
bytes. A digest identifies content, not an incarnation of stored content.
A create-only put alone cannot prevent reuse after deletion.

## Decision

Use opaque, never-reused physical identities for private data and for each
future physical generation of a published digest. Logical digest references
continue to deduplicate content; resolve them to one active physical generation
through the Modules owner, not through a storage listing or cache.

The implementation covers direct private object and chunk uploads plus
snapshot and restore copies, and maintenance-only namespace object migration.

## Sources of truth and ownership

Modules owns permanent physical allocation evidence in its own database.
The storage runtime remains a direct object-store composition library.
The permanent allocation table is keyed globally
by storage key and records tenant, data owner, namespace instance, publication
state and one-way retirement time. It is not a second object metadata index.
The current live object/chunk/snapshot row remains the owner reference;
allocation evidence remains after that row disappears. Snapshot copy intents
also persist the source namespace identity so source bytes cannot be read from
a different owner instance on replay. Their complete physical identity
(source/target key and namespace, owner, operation, manifest evidence and
idempotency digests) is immutable and the row cannot be deleted; only its
intent -> staging -> committed state and one-time commit timestamp may advance.

## Invariants

Reserve the exact destination key and commit before any external create. A
duplicate allocation is an error, never a retry using that key. The only
publication transition is reserved to published, in the same owner transaction
as live metadata. Published keys may transition once to retired before an
authorized delete; retirement is irreversible. The database forbids deletion,
identity rewriting, state reset and retirement reversal. No remote storage call
holds the owner SQL transaction. Failed or ambiguous reservations remain
reserved and do not authorize collection.

For direct object and upload-chunk reservations, a host-only absence
reconciliation command may settle an exact previously allocated, unreferenced
canonical physical identity. The owner independently authenticates current
authority, retention/hold policy, provider identity and evidence that the
original dispatch cannot start or cause further effects, including paused
workers, prior deployments and provider retries. A provider HEAD observation
of absence is additionally required between two authorized transactions;
a visible object or unknown observation does not authorize abandonment.
This command issues no DELETE and cannot turn a collision or ambiguous
response into deletion authority. It commits immutable evidence and the
one-way reserved-key abandonment atomically under the namespace and key
fences. Published, foreign, referenced, snapshot/restore/migration and
unattributed keys cannot be adopted by this command. Exact receipt replay
requires current authority and cannot replace the attestation. This is
logical absence of the exact key, not proof of physical version reclamation.
Independent host evidence, provider cleanup where necessary, and coordinated
deployment writer exclusion remain required; no default verifier is enabled.

## Non-goals

No additional event, UI, channel, locale or currency authority is introduced.

## Data, transaction, and concurrency boundary

Snapshot/restore intents bind both source and destination namespace identities.
A source must match the exact snapshot object/manifest and be published and
non-retired before copying. A target may be written only while reserved. If a
published target is missing, retry fails closed instead of recreating bytes at
the same physical key. Snapshot collection retires all snapshot keys atomically
with the durable collecting decision; resumed deletion validates the exact
retired identity and accepts NotFound. Object GC retires the exact key in the
same transaction as its durable claim. An old worker cannot delete a later
allocation because the key can never be reused. Unregistered historical
orphans cannot be reclaimed automatically.

For the digest CAS cutover, the permanent `module_artifact_blob_generations`
ledger is the active mapping: at most one published row per digest. Each row
owns a unique, immutable generation UUID and storage key. New rows begin
reserved; publish only verified bytes, and retire only under a committed
delete claim. Retired rows retain the exact claim revision; they cannot be
reset or deleted. A fresh generation may use the same logical digest, not
the same physical key. Migration 000233 establishes these relational
invariants and seals the existing digest revision authority against deletion,
reset and skipped increments. It does not activate generation-based storage.

Use a separate platform object layout, `<prefix>/objects/platform/generations/<uuid>`,
disjoint from digest-derived objects and staging. All publication and deletion
commands must bind the exact generation/key under the same per-digest fence.
Publication admission may not rely on an expired reservation. A retried or
late create into an abandoned key must never become the active generation.
The owner must prove all writers for that exact key have quiesced before
collection of reserved orphan bytes. Completion must validate the exact
generation and claim; absent bytes are not evidence for a different generation.

The cutover must include node-agent materialization, host download/readers,
publication, inventory and GC together. An agent must receive an owner-issued
generation locator bound to the exact authorized digest; it cannot discover
the active mapping by listing storage or infer it from the digest. Drain
digest-only workers, verify legacy bytes, allocate/copy fresh generation keys,
then switch owner readers and writers coherently. Do not infer generations
from old GC revision history, and do not reclaim legacy deleting claims by
timeout. Until that cutover is wired and verified, the existing digest-path
adapter remains the active runtime and generation rows are schema preparation
only for the ordinary production composition. The explicit owner generation
store supports staged publication and verified active-generation reads now:
its generation ID is the one-shot stage ID, its allocation commits before PUT,
and publication rechecks the exact lease timestamps under the digest fence.
Already active generations are verified rather than rewritten; concurrent
loser allocations remain reserved. Legacy GC protects active generations,
and the generation adapter rejects digest-only deletion and inventory.
Migration 000235 binds the existing durable candidate to an optional immutable
generation UUID. Legacy candidates remain null; an old marked intent cannot
supply grace for a new physical generation, and a legacy deleting claim is
never reinterpreted. The explicit generation reconciliation path enumerates
owner ledger entries, commits an exact-generation claim and irreversible
retirement in one transaction, then deletes only the canonical generation
key. Recovery requires the same candidate UUID binding and retirement
revision; repeated delete including NotFound is safe without lease takeover.
Completion checks the binding and revision under the digest fence; a delayed
worker cannot clear another claim. Reserved orphan collection is excluded.
Do not mix the two live compositions.
Migration 000236 introduces permanent legacy copy attempts and a single
selected verified receipt per digest. Preparation may run without activating
a generation: allocate and commit a new reserved UUID under the digest fence,
reject active generations and deleting claims, create-only copy the verified
legacy bytes, rehash source and exact destination and record size/verification
evidence. The attempt identity and receipt are immutable, and ordinary
publication of any copy allocation is forbidden. Retry after an uncertain
create uses a fresh UUID; replay of the selected receipt verifies both
objects and never recreates missing bytes. Concurrent losers remain reserved.
This evidence is not a storage freeze, a complete inventory, or proof of
external-effect quiescence. Before promotion a later durable cutover must
re-verify the frozen complete inventory and exact selected targets, prove
legacy effects drained and switch every live consumer together. No legacy
source deletion is authorized by copy preparation.
Migration 000234 permanently binds node claim UUIDs to the exact assignment
and optional generation UUID. An old claim cannot resolve a new generation
on replay; replay, heartbeat and report require the original binding to
match current owner evidence. The agent receives only the canonical UUID
locator and verifies the digest without fallback, then echoes it in the
report and health evidence. Existing claims remain legacy. Drain old agents
and claims before enabling generation publication for the live fleet.

### Durable storage cutover authority

The platform CAS cutover has one permanent owner row, initially `legacy`
at revision zero. An explicit trusted maintenance command starts a unique
drain operation (`draining`, revision one), retaining the operation UUID
and start time. The admission fence rejects new publication reservations,
new GC delete claims and new node assignment claim identities once draining
starts. Existing reservations, delete claims and node claims can settle;
automatic expiry reaping of publication reservations is suspended under the
same cutover-row fence. Expiry alone is not settlement. On PostgreSQL admissions hold a shared
lock on the cutover row until commit; the phase transition takes the row
write lock and does not lock individual digest or assignment rows. SQLite
serializes writers. New admissions fail on missing/closed authority.

A second transition records `database_drained` (revision two) only when
the persisted publication-reservation table, deleting GC candidate set and
active node assignment claim set are all empty. The same drain UUID and
start time remain immutable. The check is not based on lease expiry or a
caller-provided counter. Both backends enforce exact monotonic transitions
and forbid deleting, replacing or resetting the row. Retry of the same
drain operation observes the current state; another operation UUID is
rejected. No public tenant/browser command is introduced.

Database-drained is deliberately distinct from `frozen`: it proves that
these durable admissions have settled and cannot be newly issued, not that
all processes, external PUT/DELETE requests, unreserved legacy adapter
calls, node caches or provider credentials are quiescent. Actual worker
drain/fencing and a complete frozen inventory need separate authoritative
evidence. The later freeze, verified inventory, coordinated activation and
legacy retirement transitions must not be callable until their own gates
exist. Legacy readers are unchanged and prepared copies remain non-serving.
The maintenance boundary is intentionally irreversible; do not begin it
against a serving fleet without the complete cutover runbook and release
verification.

### Durable legacy published-object effects

Migration 000238 adds a permanent per-attempt receipt for every legacy
published-key PUT or DELETE issued through the owner-composed CAS adapter.
Before dispatch the owner commits a fresh effect UUID, kind, digest, exact
canonical key, admission revision and start time under the same phase
admission fence. No database transaction spans remote I/O. Only legacy
phase may admit another attempt; a committed attempt can return after drain
starts. The adapter records a terminal returned outcome on the exact
receipt for successful requests or definitive provider responses (create
collision/precondition and delete NotFound). It still verifies content or
propagates the original storage error as applicable. Unknown errors,
cancellation, crash or ambiguous settlement leave unresolved evidence;
no TTL, retry, receipt deletion or another attempt clears it. Returned
means the adapter observed a terminal response, not independent proof that
every provider-side retry has quiesced.

Database-drained now also requires absence of unresolved effect receipts.
An already issued durable reservation or delete claim whose storage call
was not admitted before drain must be reconciled, not dispatched under a
new legacy attempt after closure. The production node agent composes a
read-only CAS adapter; existing low-level unbound constructors are retained
for isolated storage/test composition and do not provide the owner fence.
No legacy storage permission can be inferred from those constructors.
The journal covers published digest keys, not separate staging or generation
keys. Older binaries and direct provider clients can bypass this software
boundary; coordinated rollout, worker shutdown/credential fencing, provider
quiescence and explicit reconciliation of unresolved effects are still
required before a future frozen state. Do not equate an empty receipt set
with a fleet shutdown acknowledgement.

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

See [AWS S3 operator procedure](../crates/utils/rustok-storage/scripts/README.md#aws-s3-cas-credential-fence-maintenance-only).

## Context dimensions

Private allocations use tenant/owner/namespace context and PostgreSQL tenant
RLS; platform CAS generations use platform authority. Authorization and policy
remain owned by the command and effect fences.

## Events and projections

Inventory supplies evidence for reconciliation. The owner ledger supplies
allocation authority.

## Failure semantics

Historical keys with no surviving database evidence cannot be reconstructed
and still require offline reconciliation. There is no automatic legacy recovery
based on a missing candidate or expired lease alone. Every data-object GC claim,
including the first delete of a historical key, requires exact published
allocation evidence for that tenant, data owner and namespace. Surviving queue
rows were included in migration 000230; missing or mismatched evidence is
retained for offline recovery, not inferred from a filename. The grace and
reclaim clock are observed again under the owner locks before a claim.

## Migration and cutover

Drain old writers and collectors before applying the migration. Migration
000230 binds source namespace identity to existing snapshot/restore intents,
backfills known keys from live object rows, idempotency operations, upload
chunks, GC candidates, snapshot objects and copy intents, and retires keys for
snapshots already collecting. It aborts on conflicting owner mappings,
repeated operation keys, or collisions between snapshot generations and other
physical-key roles rather than guessing. The backfill excludes already allocated
keys before inserting so SQLite's permanent-key guard does not reject a valid
existing allocation. Migration 000231 makes copy-intent
physical identity immutable, forbids deletion, and enforces monotonic status
and commit-time transitions. Migration 000232 backfills namespace object-copy
source and target allocations from immutable copy evidence, rejects conflicting
scope, target aliases and ambiguous pending allocations, and binds new copy
intents/checkpoints to the physical ledger. Namespace migration reserves all
keys in its parent-intent transaction and publishes each with the reference and
checkpoint; before external create it rechecks the pending owner decision.
This check does not revoke an already-dispatched create, so external writer
quiescence remains a separate production gate. Never prune the allocation
table or downgrade it.

New private object, chunk, snapshot, restore and migration keys use disjoint suffixes
`object`, `part`, `snapshot`, `restore`, and `migration`. The remaining
published-CAS writers require a coordinated cutover with actual byte
verification, a drain of old effects, and retained generation evidence. The
target generation layout is defined above; exact-generation GC is implemented
in the explicit owner path, and verified per-digest legacy byte preparation
is implemented without activating the destination. Complete frozen inventory
migration and coordinated reader/writer/worker cutover remain pending.

## Alternatives considered

Provider-specific conditional delete is not a portable Local/S3 authority.
Time-limited worker leases and digest-only keys leave external ABA possible.

## Verification

Verify migration and immutability on SQLite and PostgreSQL including RLS,
concurrent allocation, ambiguous writes, metadata rollback, deterministic
collision after GC, delayed old deletion, absent-object retry, live chunk
protection and interrupted-claim recovery. Verify all storage providers and
the later coordinated CAS/copy cutover before declaring the decision
implemented. Tests and migration execution are not yet certified.

## Consequences

Permanent allocation trades one bounded database row per attempt and a
separate reservation transaction for non-reuse; reserved orphan bytes need
a later safe reconciliation protocol. The shared storage library owns no
domain ledger.
