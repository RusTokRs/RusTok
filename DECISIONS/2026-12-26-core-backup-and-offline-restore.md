# Core Backup and offline restore

- Date: 2026-12-26
- Decision status: Accepted
- Implementation status: In progress
- Owners: Backup (target), Installer, Modules, Storage, Distribution, Auth and RBAC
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
and isolated restoration. The target required native Backup module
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

## Sources of truth and ownership

| Fact | Owner |
| --- | --- |
| Archive format, contents, payload integrity and offline primitives | Archive library |
| Recovery point catalog, scheduling, operation receipts and archive retention decision | Backup (target) |
| Actual selected release, module identities, migrations and artifact retention holds | Existing release, Modules, Installer and respective owners |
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
cannot remove referenced artifacts or a held recovery point. Restore uses
new isolated database and Storage targets, verifies the admitted composition,
schema, identities, references and externally visible effects, and preserves
the incumbent. Cutover is a separate authenticated and explicitly confirmed
operation. Recovery-control evidence must survive replacement of the
application database, so the serving database alone cannot authorize or
journal destructive cutover.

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

Missing archive, incompatible release, unverified integrity, missing object,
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
replay, exact compatibility and corrupt/partial recovery refusal, hold
retention, isolated restore of current and earlier points, and independent
cutover evidence before admitting traffic. CI must retain redacted receipts,
not production archives.

## Consequences

One archive implementation supports independent disaster recovery and the
mandatory administration control plane. The module and mounted interfaces are
follow-up work under [HARD-304](../docs/verification/PLATFORM_HARDENING_IMPLEMENTATION_PLAN.md#phase-3--production-readiness-and-enterprise-operations);
their implementation must not block completion and verification of the
offline recovery path.
