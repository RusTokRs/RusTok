# Explicit partial backup restore

- Date: 2026-12-26
- Decision status: Accepted
- Implementation status: In progress
- Owners: Backup (target), Modules, Installer, Migration and Storage owners
- Extends: [Core Backup and offline restore](./2026-12-26-core-backup-and-offline-restore.md)
- Supersedes: Missing optional owner refusal for all restores in [Core Backup and offline restore](./2026-12-26-core-backup-and-offline-restore.md), only for the explicitly admitted partial mode
- Superseded by: None

## Context

An archive may include a custom module no longer available to its operator.
The module may never have stored data, or retained data may need to survive
until a compatible module becomes available. Requiring every optional source
owner prevents recovering the remainder of an otherwise useful installation.

## Decision

Full restore remains the default and requires the necessary source owners.
The operator may explicitly select partial restore and acknowledge a named
set of missing optional module/data-owner identities after preview. The CLI
and both Admin clients use the same typed operation and warning/receipt
contract. The preview lists absent modules, known dependencies, affected
capabilities, and owner-supported evidence of absent, retained or unknown
data. Unknown is not zero. Acknowledgment is scoped to the exact archive,
target, missing owner set and compatibility plan; a changed input needs a
fresh preview and confirmation. Never assume consent from a generic force
flag or from the archive itself.

## Sources of truth and ownership

The archive and verified owner migration inventories identify recovery data.
Modules and owner contracts determine presence, dependencies, data
ownership and whether the remaining composition is safe to serve. Backup
owns the plan, exception list, operation admission and durable result.
The target module catalog does not rewrite source data ownership.

## Invariants

An explicit optional-owner exception is not authority to delete its data.
Retain the original archive, and retain missing-owner records, objects,
settings and migration history in the isolated recovered copy whenever
present. They remain inaccessible to active owners without their own
authority. Never initialize a new empty instance over retained data or
apply another owner's migrations to it. Later installation reconciles the
same stable owner identity and compatible migration history.

Core requirements, dependencies of active owners, integrity, security and
tenant isolation are not bypassed. Unknown or unsafe cross-owner integrity,
migration or authorization remains a serving refusal. An operator may
still recover a verified archive into an isolated non-serving inspection
target; do not report that target as a successful installation restore.

## Non-goals

No generic schema deletion, table guessing, cross-owner data merge, grant
bypass, or unsupported downgrade. Partial restore does not silently discard
data or promise that skipped functionality will work.

## Data, transaction, and concurrency boundary

Bind the exceptional plan and acknowledgment to immutable archive evidence,
admitted target identity and current operator authorization, and revalidate
before execution. Keep excluded owner history distinct from active migration
claims; apply only the verified plan for active owners, under the same
migration and writer fences as full restore. If the migrator cannot account
for preserved history safely, refuse activation until reconciled.
Cutover remains a separately authorized action after verification of the
isolated target. Preserve the incumbent and protected recovery point.

## Context dimensions

Use current platform operator authority for whole-installation recovery,
not ordinary tenant grants or restored credentials. The exception is
installation-wide and does not activate or grant an omitted module for
any tenant. Retain operation correlation and current policy evidence.

## Events and projections

Report a distinct partial outcome and precise exclusions, unavailable
capabilities and retained/unknown data status. Keep excluded owner jobs,
consumers and projections stopped. Reconcile active owner dependencies
and external effects before serving.

## Failure semantics

Default restore refuses missing required source membership. Explicit
partial restore refuses unacknowledged missing owners and any Core,
required dependency, integrity or authorization failure. No option
changes corruption/trust checks. A failed isolated restore is not cutover.

## Migration and cutover

Deliver after portable module-level migration admission. Verify complete
and partial restore plans against the same archive format and owner
registry. Introduce no alternate archive format or parallel execution
engine; partial is a policy of the same operation.

## Alternatives considered

Requiring every optional module forever blocks custom-module recovery.
Unconditionally ignoring absent owners can break constraints or erase
data. An explicit named exception with retained data provides recovery
flexibility without making force a universal bypass.

## Verification

Restore an older archive into a newer independently composed target with
one absent optional custom owner with no data; require explicit acceptance
and report partial recovery. Repeat with retained owner data and objects:
verify unchanged values, inactive access and later compatible owner
installation. Verify the unknown-data warning without claiming that it is empty. Test refusal
without acceptance, changed exception set, missing Core or required dependency,
cross-owner constraint
failure, corrupt archive and unauthorized caller before serving. Verify
the full restore path and CLI/Admin parity independently.

## Consequences

Operators can recover a useful installation without unavailable optional
modules while knowing exactly what is absent. Data retention and recovery
safety remain mandatory. The isolated import is implemented; serving admission remains target behavior.
The [restored journal migration phase](./2026-12-26-restored-journal-migration-phase.md)
provides the distinct executor boundary without changing ordinary prefix execution.
