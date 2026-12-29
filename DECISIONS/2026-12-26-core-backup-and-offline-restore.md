# Core Backup and offline restore

- Date: 2026-12-26
- Decision status: Accepted
- Implementation status: In progress
- Owners: Backup, Installer, Modules, Storage, Distribution, Auth and RBAC
- Extends: [Core and Optional modules](./2026-02-19-module-kind-core-vs-optional.md), [Axum runtime and platform CLI boundary](./2026-07-02-axum-runtime-and-ops-cli-boundary.md), [Module release rollback safety](./2026-08-06-module-release-rollback-safety.md)
- Supersedes: None
- Superseded by: None

## Context

Recovery must remain possible when the application, its database, or its
administration interface is unavailable. Operators also need a discoverable
and schedulable backup workflow from a healthy installation. The
[rustok-backup-archive utility](../crates/utils/rustok-backup-archive/README.md)
already provides offline archive primitives, but is not a runtime module.

## Decision

Keep `rustok-backup-archive` as an independently usable CLI and reusable
Rust implementation of archive capture, verification, compatibility preview
and isolated restoration. The required native Backup module
(`backup`, `rustok-backup`) is Core, not an optional tenant capability.
It cannot be disabled or withdrawn from the installed composition.

Backup owns operator-facing scheduling, inventory, retention decisions,
durable operation state and admission to backup and recovery workflows. It
uses the utility's typed library boundary for archive operations, not a
second archive implementation, untrusted shell commands or parsed CLI
console output. Running privileged offline operations belongs to an
explicitly isolated operator execution boundary, not the serving web request.
The standalone utility remains usable without the module or live platform.
A module-local CLI adapter can expose connected operations through
`rustok-cli`; both Leptos and Next Admin use the same typed Backup owner
operations. The server does not link the CLI runner.

### Manual capture intent versus a scheduled firing

A Create Backup action is an explicit, one-shot installation-wide operator
intent, not a temporary edit of the repeating schedule or a fabricated due
slot. The serving request authenticates current host Manage authority and
records a unique request ID, its attributed actor and an already enrolled
vault ID in the independent Backup control database. It accepts no source
database, credentials, path, writer roster or executable from the caller.
The ledger clock sets a five-minute admission deadline; this is the time in
which an independent worker may claim the request, not a limit on a running
capture. Exact same-actor/payload retry preserves the original lifetime
and state; another request cannot overwrite the sole unclaimed pending
intent. Before claiming, explicitly cancel or append a terminal expiry
record under the installation-wide capture coordination lock. Expiry or
cancellation cannot interrupt an already-started capture or authorize retry.
An expired request requires a new deliberate operator request.

Use the same exclusive capture claim, writer drain/reconciliation, source
and vault pins, PostgreSQL write fence, canonical archive and catalog
publication pipeline as scheduled captures, with distinct manual versus
scheduled claim origin. Never invent a schedule revision or due epoch for a
manual operation. The worker must recheck the exact live unexpired intent
and current independent execution policy under the shared claim lock
before any privileged effect. No automatic lease takeover, capture replay,
serving cutover or claim admission from an operator HTTP response. Until
that worker path is available, do not expose a connected Create action
that would merely queue an unexecutable request or report a completed backup.
After the independent worker path is verified, connected admission still
requires explicit deployment opt-in: a serving-side opaque manual destination
UUID matching the independent worker's pinned vault and the installed manual
claim schema. Enrollment alone does not select a destination; schedule state
does not select it either. The deployer must run the matching independent
worker with adequate polling cadence and current writer/source/vault policy.
Configuration is not a heartbeat or guarantee that a worker is online, and
the five-minute admission expiry remains authoritative. Exact status and
unclaimed cancellation remain accessible to Manage even if the deployment
disables new admission. No caller-supplied worker, actor or physical binding.

### Module-level restore compatibility

The ordinary full-restore rules below remain the default. The later
[explicit partial restore ADR](./2026-12-26-explicit-partial-backup-restore.md)
permits an operator-confirmed exception for named missing optional owners,
without relaxing serving or data integrity gates.

A data recovery point is portable across independently composed builds.
The compatibility unit is the stable module/data-owner identity and applied
data/migration contract, not a preset, binary, release-bundle digest or build
version. The source build label may be retained for diagnostics; it is never
a required match or a prerequisite to restore. Capture all selected data
owners, including disabled modules with retained data, and the exact applied
migration identities/digests and cross-owner prerequisites. Capture the
actual owner package versions and required data-contract identities, not
merely a reviewed manifest or slug. Any shared platform migration state must
also be accounted for through its canonical owner.

A connected read-only membership diagnostic may project the immutable,
verified archive passport into the independent Backup catalog and compare
it with the host's current native registry, without archive bytes or any
tenant enablement assumption. A registered owner is not an attested
installed release or an active tenant capability. Missing, additional and
version-different registrations are diagnostic; only archived registry
versions (not manifest requirements) are comparable. Neither equal
versions nor complete membership authorizes restoration, exclusion or
migration. Continue to use the independently verified offline archive and
target evidence for actual full/partial recovery admission.

#### Registered modules and shared schema contributors

Runtime registration and executable data ownership are separate facts.
The [pilot composition](../docs/modules/module-presets-plan.md#reduced-server-cargo-dependency-inventory)
already selects Flex's attached schema and historical migrations in Core
without selecting standalone Flex. The migration owner explicitly declares
such a shared schema contributor in its canonical exported inventory;
the signed target inventory digest binds that declaration. An absent
registry entry alone does not prove a contributor is intentionally
schema-only. Keep the exact registered module roster and the distinct
schema-only contributor roster; neither activates the standalone module.

When a historical archive records an applied contributor without a runtime
registration, only an explicit declaration in the reviewed target inventory
can account for that contributor, with the exact retained owner, migration
identity, local source fingerprint and canonical prerequisites. Historical
exports without the declaration do not fabricate it; the newer target
must account for the original history. Reject any other unregistered
contributor, unknown owner, missing applied history or named exclusion of
a retained shared schema. Do not add phantom runtime modules, discard the
schema, or promote Flex to mandatory standalone Core. Signing the target
roster and inventory remains independent of archive/source provenance and
current restore authority. The separate case of removing a previously
registered optional runtime while retaining its schema requires an explicit
admitted policy; do not treat it as the ordinary schema-only path.

The ordinary path is forward restore onto a fresh compatible target. Newer
module versions are expected to support the retained published migration
history: admit the missing modules, restore the source data to an isolated
target, validate the source journal against the target's owner-declared
migration chain and apply the exact reviewed forward plan in dependency
order. A target may contain extra modules; initialize their new state
through owner migrations and normal admission, without inventing source
data or overwriting restored data. Extra membership alone does not block
restore. A module already present but disabled is an enablement candidate,
not a new tenant grant. Never infer effective tenant policy from defaults,
restored grants, or module membership.

A version difference alone is not a refusal, and equal versions are not
proof of schema compatibility. Reject missing owners, unknown ownership,
changed or missing applied migration identities, unsupported migration
paths, conflicting extra-owner schemas and failed migrations before serving.
An older target is not implicitly compatible; downgrade requires its own
explicit owner-supported path. Historic compatible artifacts can be useful
for an exceptional staged upgrade, but ordinary backup retention must not
pin every source build. The selected **target** must be an authenticated
admitted composition; release rollback and holds on specific artifacts
remain a separate owner contract.

## Sources of truth and ownership

| Fact | Owner |
| --- | --- |
| Archive format, contents, payload integrity and offline primitives | Archive library |
| Recovery point catalog, scheduling, operation receipts and archive retention decision | Backup (target) |
| Actual selected target composition, module identities, migrations and independent release retention holds | Existing release, Modules, Installer and respective owners |
| Database, Storage, broker and external state | Their respective authorities |
| Current operator permission and tenant/security authority | Auth, RBAC and Tenant |

The archive records data and its recovery identity, not executable binaries
or destination credentials. Release artifacts have separate protected
retention. A catalog may index archive metadata; it is not a substitute for
the archive or evidence of its integrity.

## Invariants

- Core membership does not grant permission to view, download, delete or
  restore installation-wide data. Module enablement is distinct from backup
  schedule enablement; the latter remains configurable.
- Missing required source modules are diagnosed before restore. Present but
  disabled modules and target supersets are reported; activation needs actual
  runtime identities, migration compatibility and current policy.
- A historical point can be restored on a compatible admitted composition.
  The target's deployment configuration and current external authority remain
  separate. Neither backup nor restore silently replays external effects.

## Non-goals

This decision does not substitute platform recovery for individual
owner-scoped artifact recovery, deployment rollback or tenant import/export.
It does not define live database merge or automatic destructive recovery.

## Data, transaction, and concurrency boundary

Schedule/configuration edits and operation claims need durable owner revisions
and idempotency. Coordinate capture with all relevant writer and deletion
fences; publish only a verified complete recovery point. Archive retention
cannot remove a held recovery point or override an independent release
artifact hold. Restore uses
new isolated database and Storage targets, verifies the admitted composition,
schema, identities, references and externally visible effects, and preserves
the incumbent. Cutover is a separate authenticated and explicitly confirmed
operation. Recovery-control evidence must survive replacement of the
application database, so the serving database alone cannot authorize or
journal destructive cutover.

### Independent recovery control journal

Use a dedicated owner-operated PostgreSQL control database in a separate
physical cluster and independently administered backup domain. Explicit
offline initialization provisions an empty private database only. Pin the
control database name, cluster system identifier and database OID through
trusted configuration, require a non-superuser owner with PUBLIC CONNECT
denied, and reject the restored target cluster. These observations are not
endpoint authentication or rollback protection for the independent control
store; production must verify both. No archive credential or restored
application row authorizes this database.

The first owner backend implements an append-only exact operation binding
and ordered Reviewed, Migrated and Verified evidence checkpoints. The
signed execution CLI records Reviewed before starting data DDL, persists the
exact terminal receipt digest after completion and the combined verifier
persists the attested verification result before returning success. Row
locking, phase prerequisites and immutable uniqueness serialize writers
and make exact retries stable; conflicting evidence cannot replace a
recorded checkpoint. A physical isolated PostgreSQL database incarnation
(cluster system identifier and database OID) belongs to exactly one
recovery operation in the pinned independent control ledger. A different
operation/actor/archive or changed database label does not create another
claim on that incarnation, even after verification. A retry uses the exact
original operation and binding; a different recovery provisions a new
isolated database. The unique claim is immutable and acquired atomically
with Reviewed, before data migrations. Existing independent ledgers need
an explicit additive upgrade proving there are no duplicate incarnation
claims; do not discard or merge ambiguous history. Renewed execution authority for an identical request
can resume without changing the Reviewed record. A missing checkpoint
requires explicit reconciliation, never implicit serving or worker
admission. The independent control database does not acquire operation
authorization from the restored application database. Production issuer,
current policy, authenticated transport, external rollback protection,
connected current-operation admission and explicit cutover remain open.

## Context dimensions

Whole-installation recovery crosses tenant boundaries. Restrict it to current
platform operator authority; never infer it from ordinary tenant grants or
restored credentials. Tenant-scoped exports, if later supported, need their
own boundary. Use UTC capture instants, explicit schedule timezone and durable
operation correlation. Locale belongs to the UI; channel and currency do not
select platform recovery authority.

## Events and projections

Expose redacted progress and terminal receipts through the owner operations.
Projection and broker reconciliation are part of the restore verification,
not proof that an operation may be replayed. A recovered schedule and worker
state do not start executing until the target is independently admitted.

## Failure semantics

Missing archive, incompatible owner/migration contract, unverified integrity, missing object,
ambiguous authority or incomplete capture/restore fails closed before serving.
Preserve failed isolated targets for inspection and keep the previous
installation recoverable. CLI verification and recovery remain available when
the web control plane is unavailable.

## Migration and cutover

Finish and verify the offline primitives and coordinated recovery contract
first. Introduce the Core module in all shipped compositions, with the
canonical native manifest, registry, owner migration, permission and client
contracts updated together. No placeholder registration or second legacy
archive logic. This ADR records target membership, not a claim that the module
is currently compiled, mounted or available.

## Alternatives considered

A web-only module would disappear with a failed application. A CLI-only
design lacks scheduled operation management and a consistent Admin workspace.
A separate implementation in each client would diverge on archive and restore
semantics. An optional module could remove the control plane from a required
installation.

## Verification

Prove standalone restore with the application unavailable; compare live
operator CLI and both Admin clients through one owner path. Reject Core
withdrawal in manifests and tenant lifecycle commands. Verify current
authorization, two-tenant isolation of ordinary callers, schedule and operation
replay, migration compatibility and corrupt/partial recovery refusal, hold
retention, isolated restore of current and earlier points, including a
historical module set restored onto a newer differently composed target,
missing/disabled owners, safe extra-owner initialization, changed applied
migration refusal and independent
cutover evidence before admitting traffic. CI must retain redacted receipts,
not production archives.

## Consequences

One archive implementation supports independent disaster recovery and the
mandatory administration control plane. The module and mounted interfaces are
follow-up work under [HARD-304](../docs/verification/PLATFORM_HARDENING_IMPLEMENTATION_PLAN.md#phase-3--production-readiness-and-enterprise-operations);
their implementation must not block completion and verification of the
offline recovery path.
