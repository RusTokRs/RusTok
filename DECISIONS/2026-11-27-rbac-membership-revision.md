# Durable RBAC membership revision

- Date: 2026-11-27
- Decision status: Accepted
- Implementation status: In progress
- Owners: RBAC (membership history), Auth (invitation binding)
- Extends: [RBAC source of truth](2026-02-26-rbac-relation-source-of-truth-cutover.md), [Account recovery revision](2026-11-26-auth-recovery-revision.md)
- Supersedes: None
- Superseded by: None

## Context

Removal and reassignment of the same role can revive an older invitation.
Current grants and global cache generation are not a per-user history.

## Decision

RBAC owns a nonnegative signed 64-bit membership epoch on the user row.
Database triggers advance it on actual insert, delete or changed user/role
identity in user_roles, including cascades. A move advances both subjects
once. Exact no-ops and conflict-do-nothing inserts do not advance it; rewriting
a set via delete/insert conservatively advances it. Rollback rolls back the
epoch. Overflow and decreasing the epoch fail closed. PostgreSQL rejects
TRUNCATE of user_roles; maintenance must use row deletion. SQLite rejects
relation-ID replacement across users to prevent silent conflict-delete bypass.
Migration 000013 replaces the ordinary-DML non-reuse assumption with a
permanent UUID witness for all users present at cutover or inserted later.
A deleted user UUID cannot be recreated, and user ID updates are forbidden.
Trusted maintenance must not disable triggers; pre-cutover deleted identities
and privileged restore remain outside the witness history.

The epoch update locks the same user row as Auth's issuer mutation fence.
SQLite readers must already own its write fence. Writers should lock users
before changing relations. Migration 000006 adds a PostgreSQL BEFORE ROW
guard: lock old/new surviving user IDs in UUID order with FOR NO KEY UPDATE
NOWAIT, then old/new referenced roles for insert/update with FOR SHARE
NOWAIT. This precedes tenant validation and retains revision/FK authority
through the AFTER trigger and commit. A late competing writer fails with
SQLSTATE 55P03 instead of waiting for a parent while holding a relation row.
DELETE locks only the surviving revision parent; a cascaded deleted user
need not be resurrected. Active parent RLS is rejected because hidden rows
cannot establish complete authority. SQLite retains its single-writer
protocol. Retry the entire transaction after contention; bulk child-row
ordering and cascades before the row guard are not globally proven.

Auth stores the exact epoch separately from account recovery revision.
Acceptance checks both before consuming the credential. Migration revokes
unconsumed legacy invitations without guessing their epochs, retaining
consumption and prior revocation history. Down revokes outstanding invitations
before removing the binding. Drain old binaries before migrating and deploy
matching issuers and acceptors together; no live security-store downgrade.

## Boundaries and verification

No wire or public DTO changes. Role-grant and module-policy history require
separate epochs. Trusted database administration and joint database rollback
are outside this guarantee. Source regressions cover rollback, ABA, no-op,
owner transfer, cascade, overflow and cutover. Compilation, fresh/incremental
schema, PostgreSQL contention and Auth transport evidence remain unrun.

Migration `m20261128_000004_fence_rbac_static_parent_cascades` additionally fences static FK children and surviving
revision owners before PostgreSQL parent DELETE. This closes the scoped
child tuple wait preceding row triggers for user, role and permission
parents. It does not make cross-owner or tenant-wide cascades globally
nonblocking. The deferred generation writer and native FK actions remain
unchanged. Runtime evidence is pending.

## Revision-owner relation write mode (2026-12-01)

Migration `m20261201_000216_fence_static_revision_write_modes` strengthens the PostgreSQL BEFORE
relation guard for the revision owner from `ROW SHARE` to `ROW EXCLUSIVE
NOWAIT`, preserving read-only FK parent modes. The AFTER revision update
cannot then wait on a conflicting table lock upgrade after acquiring a
child row. Contention remains 55P03; retry the complete owner transaction.
Existing row order, triggers, deferred generation and SQLite are unchanged.
Quiesce relation writers for cutover. PostgreSQL source regression unrun.

### Exact static relation revision successors

Migration `m20261201_000241_verify_static_relation_revision_successors` replaces existing membership and grant relation revision writers in place. Each surviving affected user or role must persist exactly predecessor + 1; a transfer advances both distinct owners once, an exact no-op advances neither. Suppressed or rewritten updates abort the relation statement and its generation effects. A deleted cascade parent needs no revision. PostgreSQL retains the parent fences, checks complete visibility, and reserves the revision write mode and exact owner rows with NOWAIT. SQLite uses empty command views to verify the exact successor without persistent staging state. Global invalidation generation and role-identity-only revision logic remain separate and unchanged. Quiesce relation writers for cutover. This is not a DDL/restore boundary or proof of global lock ordering. SQLite and opt-in PostgreSQL regression sources are unrun.

## Sources of truth and ownership

RBAC owns user-role membership and its user-row epoch. Auth reads the epoch through the owner
boundary when binding an invitation.

## Invariants

A changed membership advances the affected user. A move advances both principals while no-op
writes preserve both epochs.

## Non-goals

Role permission contents remain subject to the separate role-grant revision. This is not an
invitation policy or cache schema redesign.

## Data, transaction, and concurrency boundary

Use the existing membership transaction and database fences. The role relation and its exact
successor either commit together or roll back.

## Context dimensions

The subject and role belong to the same tenant. Bind the subject's membership history
independently of policy and credential state.

## Events and projections

The RBAC invalidation watermark and the per-user membership witness serve separate scopes.
Cached permissions do not substitute for the durable witness.

## Failure semantics

A stale witness refuses credential admission. Revision exhaustion and a missing exact successor
abort the write.

## Migration and cutover

Apply the membership migration and enable readers that bind the epoch with issuer authority.
Issue fresh invitations when the old binding cannot be established.

## Alternatives considered

A digest of current membership repeats after restore. Tracking the global invalidation watermark
alone would shift unrelated users' credential authority.

## Verification

Verify insert, delete, move and cascade, including concurrent updates and SQLite replacement
behavior. Preserve the evidence distinctions recorded below.

## Consequences

Membership churn revokes earlier issuer evidence even if the final memberships match the
original set.
