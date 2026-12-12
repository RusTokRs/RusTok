# RBAC operator role-assignment history

- Date: 2026-12-11
- Decision status: Accepted
- Implementation status: In progress
- Owners: RBAC / Auth user administration host
- Extends: [Owner-local operations](./2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md), [Tenant Parent Cascade and Cross-Owner Lock Admission](./2026-12-03-tenant-parent-cascade-lock-admission.md)
- Supersedes: None
- Superseded by: None

## Context

The built-in RBAC events describe an effective role classification. The generic
user-update event does not carry a role delta. Neither can reconstruct the exact
assigned role set for a custom role, a multi-membership repair, or a role later
renamed or deleted. Outbox delivery retention is also not an operator history
contract.

## Decision

The RBAC owner keeps an append-only operational journal of interactive
administrative replacements of the role set of an existing user. The shared
Auth user-administration transaction is the only writer. GraphQL and native user
administration already use this transaction for built-in and custom roles.

## Sources of truth and ownership

The live relation tables remain the sole role and grant authority. Historical
rows are never consulted for an access decision, and no event or worker
reconstructs or repairs the journal.

## Invariants

### Allowed states

- A changed set may have zero, one or several prior roles and exactly one
  verified destination role.
- A journal row and its role write commit together, or neither commits.

### Forbidden states

- No-op, denied or rolled-back requests must not produce history.
- Effective rank is not a substitute for a stored role identity.
- A row for one tenant must not include another tenant's memberships.

## Data, transaction, and concurrency boundary

An entry contains tenant, actor user ID, target user ID, owner-observed UTC
transition time, exact previous role UUID/slug pairs, the sole assigned role
UUID/slug, and the durable RBAC generation observed after the relation write.
The time is observed inside the transaction; it is not a database commit
timestamp. The existing generation, paired with tenant ID, is the row identity
and stable ordering key; no new counter or sequence is allocated.

The host captures the predecessor under the existing tenant, actor, target,
credential and role fences, before applying changes. RBAC reads the actual
successor under the same fences, checks it against the explicitly selected
role, and verifies the inserted journal row. The journal append precedes
outbox writes. PostgreSQL reserves the journal's insert table mode without
waiting before the generation lock.

## Failure semantics

An append failure, later outbox failure or denied settlement
rolls back the membership and journal together. An exact no-op or rejected
request produces no row. A pre-commit retry captures a fresh snapshot; an
unknown commit result is not replayed automatically.

## Context dimensions

Historical slugs and UUIDs are snapshots, not foreign keys to live actors,
subjects or roles. Renaming or deleting a role or user must not rewrite past
entries. No names, email addresses, credential identifiers, tokens, or grant
lists are stored. Entries are retained for the tenant's lifetime in this
slice. Tenant hard deletion cascades only that tenant's entries, with
PostgreSQL NOWAIT admission of the child relation and rows; SQLite serializes
writers. There is no journal purge or export operation.

The tenant-wide read requires a matching direct session and both `logs:list`
and `users:manage`. General RBAC catalog access, either grant by itself,
delegated OAuth, and service credentials do not admit a read. The host
verifies the exact original session and permission scope before and after
each page. It neither refreshes nor widens the caller's authority. The
credential context is not copied into history. Channel and locale do not
affect the assignment scope; timestamps are UTC.

Both admin hosts use `rbacRoleAssignmentHistory` through their verified
session transport. The optional exact `userId` UUID matches the historical
target. The optional exact `actorId` UUID matches the recorded author of the
assignment, not the target or the current reader. Either filter rejects nil.
The filters combine and still match deleted accounts: the query reads the
journal only, with no join to live users or roles.
Optional `occurredFrom` and `occurredThrough` are inclusive UTC calendar dates
(`NaiveDate`, ISO `YYYY-MM-DD`, years 0001–9999). Either bound can be empty.
The filter compares the recorded transition time, not wall-clock time at
read or a database commit timestamp. Reversed ranges are invalid.

The owner applies all predicates before reading up to 20 entries plus
lookahead, ordered by generation descending using the existing ordering key.
The full last UTC day is included at database precision. The `after`
cursor identifies a position in the same tenant and same effective filters;
it is not an authorization proof. Existing requests without an actor keep
their cursor representation, with or without dates.

An admitted user profile may deep-link to the mounted RBAC history view with
`history_user_id`, a validated target UUID only. The destination performs its
normal permission and session checks and starts the selected user's first
page. Other criteria remain in view state. The link neither carries nor
grants authority.

## Events and projections

Existing built-in RBAC and generic user events are unchanged. The owner
journal has no stream, projection, replay worker or transport-specific store.

## Non-goals

Initial provisioning, invitation acceptance, trusted bootstrap/repair scripts,
direct SQL maintenance, role-definition changes and account deletion are not
interactive assignment replacements. There is no backward reconstruction.

## Migration and cutover

Apply the forward-only owner migration during maintenance before starting the
new writer. Drain older writers before treating the journal as continuous.
There is no data backfill. An application rollback must preserve the journal.

## Alternatives considered

- Outbox-derived logs cannot recover exact custom or multiple assignments and
  would depend on delivery profile and retention.
- Database triggers alone lack the authorized administrator identity and
  would mislabel bootstrap and maintenance as interactive changes.

## Verification

Verify schema registration, exact built-in and custom membership evidence,
multi-membership repair, no-op, rollback on append/outbox failure, and tenant
cascade behavior. The SQLite owner regression covers exact snapshots, rollback,
suppressed writes, live role deletion, and tenant cascade. PostgreSQL rollout
and contention verification remain pending. Focused read regressions cover
tenant- and user-bound continuations, target filtering without a live account
join, and the need for both permissions.


## Consequences

A role update requiring a new history row fails closed if that row cannot
be persisted. The feature adds two membership reads and one owner append
with readback per actual interactive replacement. Both admin views are
read-only and show IDs and historical role slugs, not profile details.
