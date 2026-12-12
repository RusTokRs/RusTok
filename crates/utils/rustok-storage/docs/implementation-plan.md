# Implementation plan for `rustok-storage`

## Target state

`rustok-storage` is infrastructure support, not a storage domain. It constructs
the direct `object_store` runtime for Local or optional S3-compatible storage,
publishes the canonical key policy, and provides backend-compatible write
metadata and signing. It owns no CRUD facade, object ledger, or domain lifecycle.

## Status

- Status: `complete`
- FFA status: `not_started`
- FBA status: `not_started`
- Structural shape: `no_ui_boundary`

This crate has no UI or cross-module business port. The status describes the
implemented direct runtime/key contract, not acceptance of current-revision
tests, external provider fencing, or production destructive maintenance.

## Runtime contract

- `StorageRuntime.objects`: `Arc<dyn object_store::ObjectStore>` used directly.
- `StorageRuntime.signer`: optional native GET/PUT presigner; non-empty keys and validity from one second through seven days are required. The provider may impose shorter validity.
- `StorageRuntime.kind`: diagnostics only; never persisted as domain state.
- `StorageConfig`: Local by default; S3 support is a Cargo feature. No runtime implicitly advertises direct public URLs. Explicitly configured delivery bases format owner-approved object-zone paths only; staging and private origin access remain separate concerns.
- Local base directories are caller placement. The portable installer target
  supplies `<instance-root>/storage`; `rustok-storage` persists no host path in
  object keys or domain state.
- Local mode cleans empty directories and exposes explicit `fsync` policy. Both constructors validate the real root, reject filesystem roots and Unix group/world-writable roots, and create new Unix roots with owner-only permissions. When fsync is enabled on Unix, every initialization syncs the canonical root and its same-device ancestor chain bottom-up, including retry after a provisioning sync failure. Mount topology remains host-owned and all visited directories need read/sync access. Async initialization is offloaded to the blocking pool. Descendant path confinement remains a host isolation requirement; the native adapter follows symlinks. No portable `PutMode::Update` support is claimed.
- Runtime initialization rejects malformed public delivery bases before filesystem or S3 setup, and rejects incomplete explicit S3 credential configuration. Public URLs are emitted only for URL-safe key segments. Source regression tests are authored; current-revision runtime verification remains open.
- `put_options` emits no attributes for Local and `Content-Type` for S3.
- Credentials come from host configuration and never enter keys, rows, traces,
  metrics, or logs.

## Key contract

All keys are relative `object_store::path::Path` values:

```text
namespace/{objects|staging}/{scope}/YYYY/MM/DD/{shard}/{id}.{ext}
namespace/objects/{scope}/sha256/{aa}/{bb}/{digest}

scope = platform
      | tenants/{tenant_id}
      | tenants/{tenant_id}/modules/{module}
      | tenants/{tenant_id}/owners/{owner_id}/instances/{instance_id}
```

Identity and time are supplied by the owner. Namespaces/extensions are
controlled lowercase ASCII; Windows reserved device names and dates outside the four-digit Gregorian year range are rejected. No mutable filename, title, locale, backend name,
or layout version enters a key. Database indexes, not storage folders, serve
domain queries.

## Completed delivery

1. Replaced custom backend/service types with `StorageRuntime` and typed keys.
2. Cut every owner over to direct `ObjectStore` operations and removed the
   forwarding facade.
3. Migrated Media, registry artifacts, module artifact CAS/data, and snapshot
   owners to chronological or digest keys. Durable staging keys also use the
   chronological policy.
4. Added Local and env-gated S3-compatible conformance for conditional create,
   read, prefix listing, multipart abort, delete, and GET/PUT signing. Expanded source coverage for concurrent create winners, immutable read snapshots, neighboring prefix isolation, multipart completion, range reads and failure cleanup. Local also exercises fsync enabled. A subprocess restart regression covers abandoned first writes and overwrites with both fsync settings. These sources are unrun; power-loss and live-provider evidence are separate gates.
5. Added live Media Local/S3 lifecycle evidence and production health/recovery
   guidance.

## Verification

Current-revision acceptance commands (not executed during this review):

- `cargo test -p rustok-storage --all-features`
- `cargo test -p rustok-storage --no-default-features`
- `python3 -m unittest discover -s crates/utils/rustok-storage/scripts -p 'test_*.py'`
- `cargo check -p rustok-storage --all-features`
- `cargo test -p rustok-media`
- `cargo test -p rustok-media --features s3 --test s3_lifecycle`
- repository guard for removed `StorageService`/`StorageBackend` APIs;
- repository guard for owner-local ad hoc durable key generation.

The S3 suites activate with `RUSTOK_TEST_S3_ENDPOINT`,
`RUSTOK_TEST_S3_BUCKET`, `RUSTOK_TEST_S3_ACCESS_KEY`, and
`RUSTOK_TEST_S3_SECRET_KEY`.

## Change rules

1. Do not add CRUD forwarding methods or domain lifecycle metadata here.
2. Evolve the single key policy through typed constructors and an ADR.
3. Keep runtime configuration, host health behavior, and owner runbooks in sync.

The AWS S3 CAS maintenance policy tool is implemented with explicit
plan/apply/inspect phases, expected bucket ownership, preserved existing
policy, conservative lifecycle/replication preconditions and exact readback.
It remains opt-in; production IAM role isolation, admin fencing, complete
target inventory, S3-compatible/local equivalents and live provider tests
remain open. See [operator procedure](../scripts/README.md#aws-s3-cas-credential-fence-maintenance-only).

## Physical recovery evidence (source only)

The Linux offline inventory script reports staging-shaped files and link,
permission and device anomalies without following symlinks or deleting files.
The subprocess regression pins the native staging suffix against actual
abandoned multipart uploads. Tests remain maintainer-run; safe physical
scavenging, mounted-path isolation and S3 multipart management remain open.

Offline Local quarantine is implemented as an explicit operator plan/apply
procedure, with identity preflight, non-overwriting links and directory sync.
It requires external writer/mount fencing and verified backups. No scheduled
scavenger or permanent deletion is provided. Execution evidence is pending.

AWS general-purpose multipart inventory and exact single-upload plan/apply/
inspect are implemented in source, with service-marker pagination, part and
configuration drift checks, and no automatic mutation retries. Lifecycle and
versioning are observed only. No live AWS verification or generic compatible
provider administration is claimed.

Unix Local exact-key cleanup preflight and surviving-directory absence sync
are implemented in source. Original native handle/root placement is checked;
external mount/writer fencing and provider-specific S3 evidence remain open.
No live or power-loss verification is claimed.

Exact-key AWS restore cleanup inspection is implemented in source with
bounded two-pass version/current-object/multipart listing and read-only
configuration drift checks. Independent provider fencing, authenticated
deployment binding and production verifier composition remain open.

AWS exact restore version removal is implemented in source for the narrow
unprotected, version-enabled, already-hidden case. All payload versions
must be absent before marker removal. Protected/null-version buckets,
authenticated writer fencing, replica/reclamation guarantees and production
completion verifier composition remain open.

Historical offline intent/receipt journals must be sealed and imported.
An uncertain physical identity is never resubmitted. Current exact-version
mutation is owner-only; authenticated writer fencing remains open.

An opt-in AWS abandoned-namespace writer policy plan/apply/inspect is
implemented in source: no writer exception, exact cleanup role ARN and
immutable ID, additive predecessor/readback, and bucket configuration
freeze. Live propagation, IAM issuance and administrator isolation,
in-flight request drain, distributed execution and production verification
remain open. Source regressions are unrun.

Modules now reserves durable per-key logical DELETE effects under its restore
authorization before dispatch, blocking repeat dispatch and unresolved hold
release. This is not distributed exact-version AWS execution; independent
uncertain-effect reconciliation and provider verification remain open.

Modules supports immutable independent reconciliation of uncertain logical
DELETE effects, with a default-deny host verifier and no automatic resend.
Production attestation authentication and distributed physical-version
execution remain open.

The owner database has exact AWS version admission and settlement commands
with global physical uniqueness and an unresolved-effect final hold gate.
Production credential issuance and verification remain open.

The owner has a concrete executor with private commit-before-dispatch
admission, raw-plan binding, pinned files and bounded transport. Python
performs read-only pre/post inspection; Rust alone dispatches exact deletion.
A concrete pinned STS issuer supplies attempt-bound credentials only after
its exact request commitment and physical admission commit. Host policy
independently approves issuer/deployment/trust and defaults to deny. The
session permits exact-version deletion and bucket metadata reads only;
explicit denies constrain other actions, resources and version IDs. The direct CLI apply command and pre-issued
executor credentials have been removed.
Local journal cutover preparation now supports permanent cooperative sealing
and deterministic bounded export of every intent/receipt filename identity,
including receipt-only and partially written records. Exact record bytes are
committed by digest; the export never settles an attempt. Source regressions
are unrun.
Distributed ingestion and global identity denial are implemented in source:
Modules preserves bounded exact exports and all filename hashes, atomically
commits an immutable platform-wide cutover and checks it before new version
dispatch or S3 finalization. Import never establishes terminal evidence.
Production completeness attestation, IAM isolation (including old binaries),
process containment and verification remain mandatory before broker activation.

The generation STS and exact-version restore CLI paths now share a Linux
process-group transport with bounded I/O, cancellation/timeout group SIGKILL,
leader PID retention until group signaling and explicit normal/error reaping.
Other platforms fail closed. This is local cooperative containment, not a
cgroup/service boundary or proof of provider quiescence; independent host
containment and IAM/provider exclusion remain production obligations.

The concrete restore STS issuer requires the reviewed S3 writer-fence plan.
It binds the exact restore selection, role ARN/ID/trust, additive Denies and
canonical fence digest before admission, then checks the entire live bucket
policy before and after AssumeRole. Bootstrap requires read-only
GetBucketPolicy on the target bucket. Policy drift consumes admission without
dispatch. Canonical fence JSON is restricted to printable ASCII and integers;
unsupported representations fail closed. Readback is not independent proof
of propagation, administrator exclusion or retirement of old credentials.
The independent authorizer remains mandatory.

Storage IAM identity purposes are now globally permanent in the owner DB.
Migration imports existing legacy/generation identity commitments, including
retired registrations, and mirrors subsequent registrations atomically.
Concrete AWS generation issuance claims a distinct generation issuer;
restore admission binds distinct restore cleanup/issuer roles in its
transaction. All use the same canonical account/immutable-role-ID digest.
The registry is a non-serving classification, not provider authorization,
retirement, or revocation. Pre-migration unrecorded issuer identities and
noncanonical historical commitments require independently authenticated
inventory; older binaries and external STS clients must remain fenced.
A recreated role is a new immutable identity, not authorization to replace
an existing reviewed ARN/RoleId fence or to inherit prior permissions.

Before either concrete AWS credential broker may issue a session, the
owner must import one independently authenticated complete historical IAM
inventory. Entries bind canonical account and immutable RoleId, purpose,
and explicit dispatch eligibility; legacy and retired historical roles
must be ineligible. All pre-existing purpose rows must be covered exactly.
The immutable manifest and eligible role map commit atomically with any
missing historical purpose claims. New roles are not automatically allowed.
An offline independently authenticated append-only change can admit a never
classified immutable RoleId before CAS registration or irrevocably revoke
an eligible role. Existing history cannot be overwritten or promoted.
Exact evidence replay reauthorizes but does not reactivate a revoked role. The host authorizer must
verify complete historical deployments, prior issuer sessions and canonical
identity commitments, including roles absent from previous journals.
Noncanonical or conflicting historical records fail closed and require
independent remediation. The generic credential provider entry is test-only;
production uses the concrete AWS adapter. This inventory is not evidence of
provider-side revocation or quiescence. No AWS policies are changed by import.
Historical purpose claims can be reused by an exact later CAS registration;
the mirror rejects different purposes without modifying the original claim.
History import fences concurrent registration and retirement writers, and
dispatch eligibility checks reject subsequently retired CAS identities and
incomplete PostgreSQL row visibility. CAS rechecks both immutable roles
in its durable dispatch and response transactions; a globally denied but
locally valid response is uncertain and its secret is not returned. Restore
rechecks both roles before handing the returned session to its executor.
The append-only change ledger serializes PostgreSQL admission readers
against change writers, and change writers against CAS registration and
retirement. A new admission must insert a new purpose; it cannot adopt a
concurrent claim or reuse the original historical seal's evidence ID.
SQLite owner write transactions fail on stale snapshot upgrades. A separate replacement admission and permanent revoke
do not alter AWS. Already admitted provider requests and delivered sessions
require independent AWS fencing and reconciliation. Replacement roles still
need exact provider plans, drain-bound CAS registration where applicable,
and a deployment-owned independent production verifier.

The owner now provides `AwsStoragePrincipalEvidenceVerifier`, a concrete
Ed25519 decision verifier for both history import and role changes. The
deployment pins the independent attestor UUID, installation UUID and public
key; the private key and AWS review credentials never enter the owner.
The signed compact JSON array is domain-separated by
`rustok.storage.aws-principal-review.v1` and binds deployment, attestor,
evidence ID, operation kind, exact canonical request digest, exact review
bytes digest, issue and expiration Unix seconds. Validity is at most 900
seconds, with no future-time tolerance; verification repeats in the owner
authorization call. Both historical import and incremental changes acquire
the same registry writer fence before invoking independent authorization;
invalid incremental input is rejected before invoking the reviewer. History order is normalized by immutable identity,
whereas any change in role, purpose or eligibility changes the request hash.
The independent reviewer must retain the signed decision and exact review
bytes in its evidence store and sign only after completing the actual
AWS and historical checks. This adapter authenticates that decision, not
live AWS state; a concrete independent AWS evidence collector/reviewer and
deployment trust-root provisioning remain required. No signing key, IAM
readback-only fallback or caller-selected trust root is supplied by the owner.

An independent, read-only current-account IAM observation collector is
available in `rustok-storage/scripts/aws-iam-principal-inventory.py`.
It pins the CLI and reviewer identity, consumes all service pages, verifies
managed policy references and default versions, and rejects observed drift
between two reads. Its exact output is an unsigned evidence input, never an
admission decision. Historical completeness, effective access, external
administration, prior-session exclusion, multi-account coverage and
production signing remain independent review obligations. See the storage
script README for deployment requirements and bounded failure behavior.

Historical STS observations can now be derived offline from explicitly
committed CloudTrail gzip log selections using
`rustok-storage/scripts/aws-cloudtrail-sts-observation.py`. The report
correlates immutable role IDs and hashed access-key identities, rejects
conflicting duplicate events, and records unresolved issuance, observed
use and expiration gaps without exporting session tokens. Local byte
commitments do not establish AWS archive authenticity or complete
historical coverage. Independently verify original AWS digest chains,
trail configuration and account/region/time coverage before any signed
decision; no automatic revocation or admission follows from this report.

The offline ordinary CloudTrail chain verifier
(`rustok-storage/scripts/aws-cloudtrail-digest-chain.py`) checks exact
AWS RSA signatures against independently pinned regional public keys,
predecessor locations/hashes, contiguous delivery intervals and every
referenced uncompressed log hash. Its report binds the exact compressed
log selection for historical STS analysis. Explicit multi-stream ordinary
coverage verifies one continuous chain per independently declared
account/region/trail/location over the same reviewed delivery interval,
with a separately pinned regional key collection and aggregate resource
limits. STS analysis runs once over the exact authenticated union. Missing
streams, shortened intervals and conflicting archive identities fail closed.
Starting digests are supported at the selected lower boundary only.
Selected supplemental backfills use the same verification path with their
original signature and generation-time regional key. Ordinary gaps remain
hard failures; selected supplemental digests do not prove complete backfill
coverage. Discovery of all historical stream configurations, original S3
provenance, backfill and event-time coverage, actual owner registry readback,
historical completeness, effective authorization and session revocation
remain independent review requirements. The report never authorizes
admission or proves provider quiescence. Source regressions authored, unrun.

The existing history import request can now be compared offline with the
authenticated STS observation and one independently committed current IAM
snapshot per selected account. The comparison matches immutable RoleId
commitments and exposes missing dispatch-eligible roles and unclassified
observations without inferring storage ownership or eligibility from use.
It does not read or replace the live Modules registry, infer revocation
from absence, or sign an admission. The owner retains its existing
transactional history and eligibility checks. Source regressions unrun.

Identified STS sessions are classified at the explicit selected event-time
end, separating observed expiration, potential remaining lifetime and
unresolved evidence. Contradictory issuance or key/role observations cannot
be reported as resolved expiration; missing credentials do not discard a
known role identity. The existing history comparison reports per-role
session counts and unresolved archive gaps. This is the bounded offline
diagnostic, not a provider revocation check or proof that unobserved
sessions do not exist. Actual provider fencing, evidence freshness and
independent signed review remain deployment/operator obligations. No new
runtime service or automatic IAM mutation is introduced. Source regressions
authored, unrun.

## AI Knowledge scope decision

No separate Storage AI integration is required by the current architecture.
The AI Media vertical and optional AI Media connector already implement the
named image-generation use case through Media ownership. Storage has no
content visibility policy, knowledge corpus or tenant-facing file catalog.
Do not create a raw Storage tool, duplicate index or agent access to operator
maintenance evidence. Any future knowledge use case requires a named consumer
and an authorized owner read contract. Existing AI connector deployment and
remote Media limitations remain in that connector's owner documentation.

## Final scoped review: delivery-base validation

The shared Local/S3 public delivery base validator now rejects empty interior
path segments, including an extra separator immediately after an HTTP(S)
authority, rather than validating a trimmed path while retaining a different
URL. A single trailing separator is still normalized. Local rejection occurs
before creating a directory. Regression sources authored, not executed.

The S3 constructor now applies explicit endpoint configuration at the native
builder's highest endpoint precedence and validates the effective inherited
endpoint as well. Explicit key pairs and optional token use the native static
credential provider as a single tuple, preventing accidental mixing with
an ambient token. The native environment/workload chain is unchanged when
no explicit pair is supplied. Regression sources cover precedence without
mutating process environment or contacting AWS; execution remains pending.

Scoped concurrency/resource review: pinned object_store 0.14.1 uses
exclusive staging creation and atomic link/rename publication; normal Local
abort/drop cleanup is native, while failed completion or process interruption
can leave staging siblings for the existing offline inventory. Standalone
native deletes do not fsync. No CRUD wrapper or process-wide lock is added.
Existing conformance now covers aborted overwrites and concurrent sibling
delete during multipart publication, with cleanup of all synthetic keys.
Signed GET is issued after PUT readback to avoid consuming its validity window
on unrelated operations. Local exact cleanup rejects writable descendants,
including when the final object is absent, consistent with offline tooling.
Actual concurrent power-loss durability and provider behavior remain unverified;
source regressions authored, not executed.

Consumer contract review: the private Modules object broker now reuses its
owner's existing bounded snapshot/restore reader instead of collecting an
unbounded provider response before integrity validation. The sandbox limit
and public error contract are unchanged. No shared Storage CRUD facade is
introduced. Source regression authored, unrun.

CAS consumer review: one owner-local streamed verified reader replaces full
response collection. Exact committed sizes constrain staged publication,
generation publication verification and legacy copy readback. Digest-only
reads still depend on provider-declared size, not an independent memory cap;
configurable admission bounds are unchanged. Source regression authored,
unrun. No additional Storage abstraction.

Registry review: the existing Modules publish-bundle envelope and receipt
integrity check now apply consistently to the server buffered download and
validation worker via one owner helper. Signed delivery remains metadata-only
before redirect; independent validation is unchanged. No new generic Storage
facade or dependencies. Source regression authored, not executed.

## Scoped source review conclusion

CAS prefix admission delegates to the typed key policy; no separate namespace
validator is retained in that constructor. The Storage runtime remains a
thin native object_store composition plus key policy, signing, URL formatting
and narrowly scoped native maintenance evidence. The domain owners retain
lifecycle and read bounds. No generic CRUD layer, second catalog, AI index,
background scavenger or replacement AWS implementation is warranted.

Remaining acceptance gates, not additional feature proposals:

- Compile and run the current-revision Storage and affected owner regression
  suites, including offline Python tooling.
- Run Local restart/maintenance checks on the target filesystem; fsync and
  process restart tests do not establish physical power-loss durability.
- Exercise the target S3-compatible backend and its actual namespace policy
  with disposable test credentials/keys. Current-object absence is not
  historical version removal or multipart reclamation proof.
- Before production AWS cutover or exact-version cleanup, provision the
  independent attestor and trust root, authenticate complete historical IAM
  and CloudTrail evidence and live owner state, establish external writer/
  credential/admin exclusion and verify provider completion independently.
  Offline observation and signed-decision verification alone do not certify
  these conditions.
- Digest-only CAS reads lack an independent expected-size cap. Preserve
  configurable admission limits; use owner-issued sizes where available.
  A future hard cap requires an explicit compatible owner contract.

This is a scoped static review, not a full repository-wide audit or an
assertion that no defects remain. Current-revision execution is pending.
