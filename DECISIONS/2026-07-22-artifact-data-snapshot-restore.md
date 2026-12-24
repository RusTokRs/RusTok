# Durable artifact-data snapshot and guarded restore

- Date: 2026-07-22
- Amended: 2026-12-12
- Status: Accepted

## Context

The artifact data owner already provides bounded structured-value export pages,
private object storage, namespace revision locking, purge tombstones, and
retention-aware object GC. Export pages cannot form a transactionally consistent
backup across pages, and object metadata alone cannot recover private object
bytes. Treating export as backup would also expose lifecycle races and leave no
durable manifest or restore audit identity.

## Decision

Artifact-data backup is a distinct owner-only snapshot operation composed by
`ModuleControlPlane`. Snapshot and restore authority bind the canonical
`(scope_id, stable data_owner_id, namespace_instance_id,
namespace_revision, data_contract_digest)` identity. Module slug, package
version, publisher display name, and installation ID are descriptive metadata,
never attach or restore authority. The owner locks that exact active namespace
instance under its authorization/RLS domain and transactionally stages bounded
structured records, logical object metadata, materialized index projections,
and the bound index-contract digest. It then copies immutable source object
bytes to private snapshot-owned storage keys and verifies size and SHA-256
digest before publishing a canonical logical manifest digest. Physical storage
keys never participate in the manifest and never cross the artifact capability
boundary.

A snapshot moves only from `staging` to `ready`. Before each object copy the
owner persists a durable copy intent binding operation, source digest/key,
destination staging/final identity, and manifest entry. Publication is
create-if-absent and a separate transaction records the verified reference.
Creation is idempotent, retry resumes the exact incomplete copy, and a
reconciler may tombstone an orphan only after proving no manifest, live target,
operation, upload session, incident, audit, or legal hold references it. Object
GC takes the namespace lifecycle lock and retains a source storage key while a
staging snapshot references it.
Per-operation bounds are 1,000 structured records, 64 objects, 8,192 index rows,
and 256 MiB of object bytes.

Restore is separately authorized and idempotent. It accepts only a `ready`
snapshot for the same stable data owner and exact compatible data-contract
identity, re-hashes the manifest and every private object, and never overwrites
an active non-empty target. Before purge, restore may target a proven empty
namespace instance at the expected revision. After purge, restore must create a
new opaque isolated namespace instance under the same stable data owner,
assemble and verify it while non-serving, then perform a separately authorized
active-reference CAS cutover. The old namespace tombstone is monotonic and is
never cleared or reused. One transaction publishes each target's logical
values, object metadata, index projections, index contract, namespace revision
CAS, audit operation, and outbox event; the later active-reference cutover is a
separate guarded step. The restore authorizer returns the exact target
`ArtifactDataQuota`; the owner revalidates that immutable quota and checks
structured count/bytes plus object count/bytes against the canonical manifest
before any restored namespace becomes active. Crash/retry before or after
cutover cannot expose two active instances or attach data by slug.

The existing `(tenant, module_slug, data_contract_revision, policy_revision)`
scope and active-empty-only restore are implementation gaps. The release-safety
cutover replaces their identity, snapshot rows, manifests, authorizers,
retention roots, restore paths, fixtures, and callers atomically; no slug-based
fallback or dual attach path remains.

Standalone cancellation after copy admission must permanently close restore
copy/PUT admission and retain the source hold. Separately authorized cleanup
binds independently authenticated external writer-quiescence evidence to the
exact manifest-bound inventory under the target/source/hold locks. The owner
atomically abandons reserved physical identities and persists the immutable
cleanup authorization before any physical deletion. The decision is not proof
of physical absence or completed cancellation. Future deletion must resume
only the authorized inventory; the source hold remains until a separately
verified terminal cancellation. Post-purge recovery is excluded from this
standalone path. Execute cleanup only against that durable authorization,
recheck the manifest and abandoned keys before and after provider I/O,
and preserve an immutable observation only after the entire inventory
returns NotFound. Retry incomplete execution by rechecking the bounded
inventory. Before any owner logical DELETE, commit one permanent per-key
dispatch reservation under the same owner locks. Record a definitive return
separately; unresolved reservations prohibit new dispatch for that key and
block absence/finalization even if HEAD returns NotFound. Independently
reconcile uncertain effects before terminal release; no elapsed-time reset.
A distinct immutable reconciliation attestation binds the exact original
logical DELETE, runtime and cleanup authorization to independently verified
terminal no-further-effect evidence. It cannot create a provider return,
permit another dispatch or replace the final absence/completion checks.
Exact replay is supported while the drain remains active; the host port
is default-deny until independently composed.
This is distinct from physical version deletion, external operator effects,
and SDK-level request retries. This is logical object absence, not erasure of historical
versions or power-loss-durable media reclamation; reappearance after an
observation fails closed. Production external writer and storage-deployment
evidence remain mandatory before final hold release. The terminal
cancellation must authenticate independent completion evidence against the
actual storage runtime, recheck absence and atomically release only its
drained hold. Preserve drain identity and audit history in immutable
authorization/cancellation ledgers before clearing the active drain fields;
terminal cancellation fences admission permanently and remains replayable
after source collection. The host verifier must receive the actual runtime
at every cleanup authorization, including before external deletion, and
authenticate the deployment commitment in the retained evidence. Nonempty
Unix Local cleanup inspects the native handle/root and exact paths before
deletion and syncs surviving directory ancestors before final release.
These observations do not establish external writer or mount exclusion,
S3 version erasure, or globally unique placement. The production verifier
is not yet composed. Read-only AWS exact-key inventory distinguishes live
objects, historical versions, delete markers and multipart uploads with
bounded complete scans. A reviewed selection and repeated observations are
not authenticated deployment identity, external quiescence or reclamation
proof, and must never independently authorize terminal release. The Modules
owner may remove an independently reviewed exact non-null version in a
version-enabled, unprotected bucket only after the key is hidden and listed
multipart effects are absent. Keep all delete markers until every payload
version is absent; do not bypass protection, guess version identity, retry
uncertain mutations automatically or treat the resulting listing as release
authority. Exact-version removal must persist exclusive durable owner admission
before obtaining attempt-bound temporary credentials or dispatching. Python
inspection is read-only; no autonomous apply path is permitted. Historical
local journals must be sealed and imported, including partial records.
An unresolved attempt is not resubmission authority even under a new plan.
Neither a local receipt nor owner admission establishes provider-side writer
fencing or terminal completion authority.
An offline AWS namespace fence may add permanent explicit object-write
Denies for an independently authorized irrevocably abandoned instance,
with no writer exception and cleanup restricted by exact role ARN and
immutable role ID. It grants no permissions and freezes unsafe bucket
configuration changes at bucket scope. Policy readback is not proof of
propagation, drained admitted requests, role issuance exclusion or
privileged administrator isolation; no terminal release follows from it.

The ordinary artifact-data object queue has a separate durable delete claim.
An indexed namespace-hold check may filter queued work, but cannot authorize a
physical delete on its own. An object hold conservatively protects its
namespace: hold admission and the durable delete claim share one database
fence, so a persisted hold prevents the claim and an outstanding claim
prevents a new hold from being accepted. An elapsed hold remains protective
until it is reaped. This does not loosen any snapshot, restore, or external
provider proof requirement.

## Consequences

- Bounded export remains an operator data-transfer feature and is not a backup
  protocol.
- A failed object copy leaves resumable staging state rather than a partially
  restorable snapshot.
- A pre-purge recovery point remains usable after purge only by restoring into
  a new namespace instance under the same stable data owner; it never resurrects
  the purged physical identity.
- Snapshot retention time and legal-hold state have an independent optimistic
  revision. Authorized idempotent commands may extend the deadline and apply or
  release legal hold, but never shorten retention.
- Collection requires separate host authorization, expiry, no legal hold, and an explicit durable policy
  snapshot with neither audit nor rollback hold. The owner persists an
  immutable `collecting` decision before deleting bytes, resumes it after
  interruption, and preserves audit rows after manifest deletion. Missing
  policy fails closed.
- Full control-plane database disaster recovery, CAS reconstruction, and outbox
  replay drills remain the separate Phase 11 platform recovery scope.

For distributed exact-version execution the Modules owner persists a
single-use admission after logical absence and under the active drain,
globally unique by commercial AWS account/bucket/key/version independent
of plan or executor, with one pending attempt per restore. Separate
independent terminal-effect evidence settles but never resets the identity.
Unresolved attempts block terminal cancellation. The host must authenticate
the exact reviewed plan, fence, deployment and exclusive executor, and
prove terminal effects independently. No live executor or offline-journal
integration is implied; the completion verifier remains mandatory.

The offline owner broker consumes the exact reviewed raw plan and pins the
executor installation before private admission, then calls the existing AWS
version operator algorithm once after commit. It retains the local durable
journal as an additional gate and returns observation bytes without settling
the effect. Explicit temporary credentials and cleared ambient configuration
do not establish IAM isolation or provider quiescence. The Linux
maintenance transport uses the canonical runtime native child owner:
authorize the pinned command at the Modules boundary, retain its exact OS
handle before async pipe registration, and reject an expected leader exit
if any executing group member remains. Forced settlement, cancellation,
timeout or partial registration never authorizes a response or a replay.
Parent-death SIGKILL stops the direct trusted tool only; independent
containment and provider verification remain required. Legacy journals
must be reconciled before exclusive cutover; independently authenticated
settlement and completion remain required.
