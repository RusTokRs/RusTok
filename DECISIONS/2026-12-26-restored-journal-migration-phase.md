# Restored journal migration phase

- Date: 2026-12-26
- Decision status: Accepted
- Implementation status: In progress
- Owners: rustok-migrations, Backup (target), Modules, Installer
- Extends: [Bounded migration execution](./2026-11-05-bounded-migration-execution.md), [Explicit partial backup restore](./2026-12-26-explicit-partial-backup-restore.md), [Core Backup and offline restore](./2026-12-26-core-backup-and-offline-restore.md)
- Supersedes: None
- Superseded by: None

## Context

A restored archive may retain the complete journal of an omitted optional
module. A newly included module can also contribute migrations earlier in
the global order than already-applied steps. The current global-prefix
contract intentionally refuses both for ordinary installation and update.
Erasing rows or marking pending DDL applied to create a prefix loses history.

## Decision

Keep the ordinary prefix runner and bounded phase unchanged. Add a distinct
restored-history execution boundary using the same neutral MigrationInventory
and StepRunner, restricted to a named isolated restored database. The plan
contains the exact captured journal rows (including applied timestamps and
contributor identities), explicitly omitted owner set, and exact ordered
pending target steps. Derive the latter from actual executable inventory,
never from arbitrary SQL, a synthetic journal or a list of names alone.

For a captured row already in the target, require the same migration
contributor and verify its target-declared prerequisites were captured.
An absent captured migration is retained as history only for an explicitly
excluded module contributor. Platform, unaccounted or changed contributors
are refused. An excluded owner must have no executable migrations in the
target plan. The target may add interleaving independent pending identities:
use the canonical target order and dependency graph for actual execution.
Transactional recovery remains required. Exact history matching is necessary,
not proof of compatible source code/schema or authority to migrate.

## Sources of truth and ownership

The applied migration journal is the durable history. MigrationInventory
owns selected executable order and contributors. Backup owns source archive
integrity, exact isolated-target acknowledgement and verified owner/source
evidence; Modules and Installer own composition/release, schema admission and
serving authority. A contributor slug is not the stable data owner or
permission to mutate its data.

## Invariants

- Never delete, rewrite, fake or repurpose a captured journal entry.
- Keep ordinary prefix and installer behavior unchanged.
- Check the original captured rows and timestamps plus the exact committed
  prefix of pending steps under the same migration session lock before and
  after each step. Unknown rows or changed captured history fail.
- An omitted owner is not executable; an active owner's unmet prerequisite
  fails rather than being assumed applied.
- Restrict the restored runner to the explicitly named create-only recovery
  database, with its non-superuser owner and no default PUBLIC CONNECT.
  Require observed primary cluster system identifier and database OID
  from the reviewed import; re-observe both on the exact locked migration
  session before and after each step. Do not infer physical identity from
  the database name or a matching journal. Observation requires catalog
  privileges provisioned externally; the archive tool grants none.
  These narrower recovery identity facts do not replace the Installer
  supervisor's separately authenticated endpoint/placement identity.
  These structural checks do not establish network isolation or authorize
  any deployment.

## Non-goals

This is not a second migration engine, general live sparse update, generic
data merge, schema confinement for arbitrary SQL, source provenance service,
or partial serving admission. No automatic archive or serving command executes it. The standalone
operator CLI may submit a digest-acknowledged isolated request, re-export
the linked inventory and enforce the restored boundary; this is not
independent owner/schema/security/effect admission.

## Data, transaction, and concurrency boundary

Reuse the same session-bound PostgreSQL lock, no reconnect and one migration
commit path. Reconcile preserved history and executed pending boundaries;
interruptions poison the runner and replay needs a new session with the
same reviewed request. Missing journal fails without installing it. Reject
nontransactional pending steps. Preserve all original applied timestamps;
the new committed prefix is observed as recorded migration identities.
Durable authenticated operation receipts and new-row timestamp reconciliation
across process restarts remain with the recovery owner.

## Context dimensions

This is whole-database, isolated operator execution. The recovery owner must
independently bind current platform operator, target, archive, source code,
schema, exclusion authority and reconciliation of external effects. Restored
credentials, a name prefix, database permissions and the phase request grant
no platform authority.

## Events and projections

No serving lifecycle or tenant grant is emitted by the runner. A committed
step is journal evidence only. Excluded owner data and historical rows remain
intact and inactive; workers and external effects await independent admission.

## Failure semantics

Abort on unknown or altered journal data, incompatible contributor or
prerequisite, excluded executable owner, wrong target or boundary, unsupported
transaction mode, migration failure or lost session. Never force past those
conditions; preserve the isolated target and original archive.

## Migration and cutover

Opt in through the separate typed restored-phase API and explicit
operator-acknowledged target CLI command; ordinary installation/update
prefix contracts do not change. Installation scope/layout marker changes
cannot become omitted module history or pending data DDL. Cross-scope
binding is a separate admitted installation operation and requires
non-destructive owner-authorized resolution before serving. Cutover, later
owner activation, source identity trust, schema checks and operator admission
remain independent. Do not select a restored database based on phase success.

### Standard composition change and layout admission

The current scoped Standard marker hashes absent migration contributors.
It describes the original installer selection rather than a data migration.
A target Standard scope change (including scoped to historically unmarked
and the reverse) is a candidate for module-level recovery, not a request to
convert the database layout. The Iggy marker instead selects a different
installation schema; crossing Standard/Iggy requires a separate
owner-supported layout conversion and is not authorized by partial restore.
An absent marker identifies only an unmarked declaration, not verified
Standard layout. Multiple, conflicting, malformed or non-platform binding
identities fail closed, even if names match between source and target.

Separate three facts: immutable captured binding provenance, actual
target executable schema and ordered owner inventory, and the current
admitted installation composition. The last fact belongs to the existing
Installer/Modules release and candidate admission boundary outside the
replaceable application database, not the archive or an operator-edited
JSON file. A changed binding remains a blocker in the ordinary runner
and serving admission. A distinct isolated execution command may consume
an independently signed, time-bounded recovery authority permit; an archive
or digest acknowledgement alone is insufficient. The read-only classifier
reports the exact two declarations and distinguishes a Standard scope
change from an unsupported layout change without authorizing either.
A separate read-only changed-Standard review may derive the exact
candidate data steps from the actual target inventory and captured
contributors. Preserve the original platform marker as a distinct
historical row; defer the target fresh-only marker, never treat it as
applied. Refuse any declared prerequisite involving that deferred marker
or unsupported execution semantics. Recompute the candidate against the
linked target's exact inventory digest and the operator-reviewed archive
handoff. A candidate is not a plan accepted by the ordinary executor;
only a subsequent independently admitted owner operation may authorize
isolated data DDL.

The subsequent isolated execution contract must independently verify source
layout and platform marker provenance, target layout and current signed
composition, owner evidence, retained-owner exclusions and all domain
migration prerequisites. A changed Standard scope marker has no data DDL
and its fresh-only migration must not execute on the restored database.
Preserve its original captured row if present; do not append a replacement
marker to the journal or delete the old one. A separate target admission
fact must bind the exact original archive and journal, selected target
inventory and owner set, isolated target identity, excluded history and
terminal journal. It must be produced by the current authorized owner
operation, not by the backup itself. Verify it and the live active schema
under the migration and serving fences; a stale, missing or foreign
admission must still refuse startup, ordinary updates and workers. Define
subsequent migration admission and later reactivation of omitted owners
against that admitted active inventory plus preserved history, not a
fabricated global prefix. The ordinary un-restored install/update path
continues using its current strict marker and prefix checks.

The default complete restore and explicit partial policy share one reviewed
import and migration handoff: full mode refuses any missing source module,
while partial requires the exact named exceptions. Both may select a
compatible superset and preserve original history. Low-level inspection
imports without target review are not eligible for this handoff.
The existing signed fresh-bootstrap receipt carries a migration-plan digest
and host composition identity; its owner verification is deliberately
separate from the archive utility's digest acknowledgement. An opaque digest
field or unverified JSON copy does not establish the actual linked plan,
current target authorization or database identity. The Installer/Modules
adapter must resolve and verify those facts before enabling cross-scope
execution, without linking the host's policy or full runtime into the offline
archive implementation.

For this read-only target comparison, a newly issued signed bootstrap
receipt must bind `migration_plan_digest` to the migration owner's
canonical linked inventory export (SHA-256 of pretty JSON plus the final
newline, prefixed with `sha256:`). This is the same digest as the reviewed
request, not a separately supplied source file or a schema-diff digest.
The native installer adapter derives it from its actual selected inventory
and matches the independently verified signed host composition, receipt
validity and reviewed digest. An earlier opaque digest is not silently
accepted. This comparison produces only a redacted diagnostic with
execution and serving authorization false. It is not a check of current
revocation, current operator or data contract, destination DB identity
or source compatibility; independent owner admission and migration
execution remain required.

### Signed isolated Standard scope execution

Use a separate `rustok.backup.standard_scope_execution.v1` signed
authorization containing the exact reviewed request digest (therefore
archive, target, original journal, physical database identity, exclusions
and steps), operation/actor identities and policy revision, verified target
signed release receipt, source compatibility and target schema evidence
digests, independently provisioned signer-key digest, and a bounded validity
interval (at most one hour). The recovery authority attests those evidence
facts; it must verify them independently before issuing a permit. An opaque
signed reference is not itself a source-code/schema inspection or a current
release revocation check. The standalone archive does not issue or sign
permits and does not supply the authority key. A separately configured
trusted key is mandatory at the execution entry point. Use the existing
canonical JSON and workspace Ed25519 verifier. Never treat the earlier fresh
installer receipt or a reviewed plan as this purpose-specific permit.

The migration owner rederives the exact changed-Standard candidate from the
linked inventory, verifies the signature and reviewed request, and checks
the permit validity before the locked session begins and before initiating
each new step. A step started in the valid window may finish and commit;
the original and committed-prefix history are still verified after it.
An expired permit cannot start more DDL; reconnection with fresh valid
authority for the exact same reviewed request reconciles the committed
prefix. Before data DDL, the execution adapter also records the exact
Reviewed operation in Backup's independent ledger. Its immutable unique
physical database claim refuses a different operation on the same cluster
and database OID, including after verification; renewed authority must
retain the exact operation binding. A different recovery needs a new
isolated database. This claim is not operator authority. The same locked
StepRunner executes only the domain data steps,
retains the historical marker and never writes the new marker. The ordinary
runner still refuses changed binding. The terminal result is a private, create-only scope completion receipt
from the exact locked observed journal, binding the operation, signed
permit digest, archive/request/inventory/release, physical database,
original and terminal journal digests and rows, retained/deferred binding
and completed data identities. It is an unsigned diagnostic evidence
document, never a serving receipt. Independent issuer integration, durable authenticated
operation receipts, actual data-contract evidence, endpoint fences and
serving/cutover admission remain open.


### Independently attested verification packet

The separate recovery verification authority signs
`rustok.backup.standard_scope_verification.v1` over the exact execution
permit, completion receipt, reviewed request, target release receipt,
reference schema evidence and full owner coverage report digest, plus its
independently reviewed roster and authenticated endpoint/mount evidence
references, operation/reviewer, current policy revision, signer identity
and validity of at most one hour. Provision a distinct verification key
and current policy revision outside restore data; the DDL execution signer
cannot substitute for the verification signer. The operator command verifies
the exact packet before connecting, re-observes the isolated live journal
and schema under the migration fence, and rechecks signature and validity
before reporting a reviewed result. An attested coverage packet cannot
prove that the signer actually checked the authoritative roster, placement
or all owner data, and no signature is a current issuer revocation or
external-effect reconciliation check. The result is read-only evidence,
not authenticated operation storage, worker admission, serving or cutover
authority. Production policy/issuer and independent durable operation
control remain explicit open gates.

## Alternatives considered

Deleting excluded journal rows fabricates history. Applying arbitrarily
filtered steps with an independent executor duplicates lock and transaction
logic. Relaxing the ordinary prefix rule silently weakens deployment update
safety. A named isolated recovery boundary preserves the normal contracts.

## Verification

Isolated CI restores a synthetic historical custom-owner archive, retains its
excluded journal row, initializes an interleaved new owner and backfills the
active owner through the real shared StepRunner. Verify ordinary prefix
refusal, wrong contributor/exclusion, changed timestamp, wrong database,
reordered steps and replay; original rows and timestamps, custom data and
Storage remain unaffected. Production admission and real deployed owner
compatibility require separate evidence.

## Consequences

Backup can compose an exact recovery execution request without modifying
history or retaining every old binary. The typed isolated runner is an
implementation prerequisite for full partial recovery, not a serving outcome.

A pre-import history candidate may explicitly select changed Standard scope
review; it binds the exact observed source and target declarations and shares
the archive evidence derivation with the later isolated receipt. The linked
read-only migration or signed target inspection independently re-derives both
declarations and invokes the same canonical scope planner without a database
connection. The original marker remains captured history; the target marker
is deferred, not pending DDL. No source authentication, current policy,
import, execution, or serving authority is granted.
