# Registry Trigger & Durable Generation Authority

- Date: 2026-12-02
- Decision status: Accepted
- Implementation status: In progress
- Owners: `rustok-modules` (registry and artifact authority); `rustok-rbac` remains the owner of permission invalidation
- Extends: [Execution-bound host capability authority](./2026-11-27-artifact-execution-capability-lease.md)
- Supersedes: None
- Superseded by: None

## Context

PostgreSQL row-level triggers execute after the executor has locked the target
tuple. The registry release BEFORE trigger previously acquired the platform
slug advisory fence at that point. Its nonblocking try-lock avoided a wait, but
it still encoded the inverse of the canonical owner order and allowed raw
release DML to acquire the slug fence late. The AFTER trigger then acquired the
release-authority witness relation and row after the release tuple was already
locked.

Canonical publication, yank, and unyank operations already know the immutable
platform slug before locking the release row. They can reserve all earlier
fences before the tuple lock and make the trigger a verifier rather than a
second lock owner.

The artifact security epoch and RBAC permission invalidation generation are
separate durable authorities. Their ordering must remain explicit; neither
may be folded into the registry release witness.

## Decision

Registry release mutation uses one owner-first order:

1. transaction-scoped platform slug advisory fence;
2. permanent `module_artifact_activation_locks` relation mode and exact
   platform row;
3. `registry_release_authority_revisions` ROW EXCLUSIVE relation mode and
   exact existing `(slug, version)` witness row, when present;
4. publication request row (publication only);
5. `registry_module_releases` row;
6. dependent release artifacts, governance events, receipts, and outbox writes.

Publication discovers slug/version with an unlocked read, acquires the first
three fences, then locks and revalidates the request row before release insert.
Yank and unyank acquire the same first three fences before selecting the release
row FOR UPDATE.

The PostgreSQL release BEFORE trigger and witness triggers only verify that
the current backend already holds the slug advisory lock, activation relation
lock and witness relation lock. They do not acquire any earlier-ranked lock.
The release AFTER trigger performs only the exact monotonic witness update; its
relation and existing-row locks have already been reserved by the owner.

Direct release or witness DML without the owner-first fence is rejected with
SQLSTATE 55P03. Privileged DDL, disabled triggers, superuser writes, and
database restore remain outside this DML contract. SQLite retains its
serialized-writer contract.

For tenant-bound direct-session security commands, the complete host
transaction order is tenant/app/user/session identity -> platform slug and
activation fence -> current module policy/RBAC role authority -> security
epoch -> operation receipt -> security state -> Outbox. The host authorizer
acquires the tenant/credential prefix first, the Modules owner acquires the
platform slug, and current RBAC role authority is then revalidated before the
security epoch or receipt. New quarantine/revoke operations reserve the
exclusive epoch before receipt reservation or state writes; exact replay still
requires current identity and RBAC authority but does not advance the epoch.
Registry release mutations without this tenant-bound host command retain the
separate platform slug -> activation -> release witness -> request -> release
order above.

RBAC remains independent: membership/grant parent locks and authorization
continuity fences precede the durable RBAC invalidation watermark, which is a
commit-tail recovery authority. The same watermark also advances when a
referenced permission identity changes (`tenant_id`, `resource`, or `action`);
description-only edits do not change effective permission authority. Its
deferred parent trigger is included in the owner's explicit transaction-tail
flush and contention remains nonwaiting. Registry release revisions, security
epochs, RBAC membership/grant revisions, and RBAC global invalidation generation
are distinct witnesses with distinct owners and must not share counters.

## Sources of truth and ownership

- `rustok-modules` owns `registry_module_releases`,
  `registry_release_authority_revisions`, and the platform activation fence.
- `registry_release_authority_revisions` is the permanent continuity witness
  for one immutable `(slug, version)`; release deletion never deletes it.
- `module_security_epoch` is the global security revocation epoch owned by
  `rustok-modules`.
- `rustok-rbac` owns role/membership revisions and the durable permission
  invalidation generation.
- Server transport adapters invoke these owners; they do not mutate these
  tables independently.

## Invariants

### Allowed states

- A canonical release insert/update/delete commits only after the platform
  slug and release-authority witness fences have been acquired in owner order.
- A release insert creates witness revision 1; a status/checksum change or
  release deletion advances the existing witness by exactly one.
- Metadata-only updates do not advance the witness but still require owner
  admission.
- An exact replay does not manufacture a new release witness revision.
- A change to a referenced RBAC permission's tenant/resource/action identity
  advances the separate RBAC permission invalidation watermark in the same
  transaction; display-only description changes do not.

### Forbidden states

- A row-level trigger acquiring the platform slug fence after locking the
  release tuple.
- A release AFTER trigger waiting for the witness relation or row after the
  release tuple has been locked.
- Raw release/witness DML committing without the owner-first fences.
- Replacing, deleting, truncating, resetting, regressing, or re-keying a
  permanent release witness.
- Treating the registry witness, security epoch, RBAC revision, or RBAC
  invalidation generation as interchangeable.

## Non-goals

- This ADR does not make privileged DDL, trigger disabling, superuser writes,
  or database restore safe.
- It does not merge registry release authority with quarantine/revocation
  state.
- It does not change RBAC permission semantics, role hierarchy, or cache
  recovery protocol.
- It does not claim global deadlock freedom for unrelated transaction paths.

## Data, transaction, and concurrency boundary

The owner acquires the platform slug advisory fence and activation row before
the witness relation and exact witness row. PostgreSQL relation and row
admission uses NOWAIT while earlier-ranked locks are held. A 55P03 or
incomplete-visibility error requires rollback of the complete owner
transaction; individual lock retries are forbidden.

For a new release version, the witness table mode and slug advisory fence
serialize insertion even though no witness row exists yet. Existing witness
rows are locked FOR UPDATE NOWAIT before the release tuple. Multi-slug
maintenance must acquire all platform slug gates in sorted slug order, then
all witness rows in sorted `(slug, version)` order.

The migration changes trigger admission only; it does not rewrite existing
release or witness data. The exact successor contract remains unchanged.

## Context dimensions

- Tenant: registry releases and the platform slug fence are deployment-global;
  tenant activation locks are not substituted for platform locks.
- Principal/auth: registry authorization remains in the owning command service;
  the database trigger verifies lock admission, not actor permission.
- Locale, channel, timezone, currency: not applicable to release identity.

## Events and projections

The registry witness is a durable continuity fence, not a domain event or
permission grant. Existing registry governance events and publication receipts
remain in their current transaction. RBAC durable invalidation remains owned
by the RBAC service and its outbox/watchdog recovery protocol.

## Failure semantics

Missing owner fences, active RLS, relation contention, missing/inconsistent
witnesses, overflow, or a non-exact successor fail closed. The caller rolls
back the complete transaction. No trigger attempts to repair a missing
activation row or acquire an earlier-ranked lock.

## Migration and cutover

Migration `m20261202_000225_require_registry_release_owner_fence` replaces
PostgreSQL trigger functions in place without changing witness data. The Rust
owner reserves the witness relation and exact row before release-row access.
Drain old writer processes before enabling the migration; old binaries do not
reserve the witness relation and will be rejected after cutover. SQLite trigger
semantics remain unchanged.

The migration is forward-only. Downgrade would restore the late-trigger lock
inversion and is therefore rejected.

## Alternatives considered

- Keep acquiring the slug advisory lock in the BEFORE trigger with
  `pg_try_advisory_xact_lock`: avoids waiting but preserves the inverted
  ownership and allows raw SQL to acquire the canonical fence too late.
- Move all registry mutation to a database stored procedure: rejected for now
  because the typed Rust governance owner already has the command context,
  authorization, idempotency and transaction orchestration; the trigger can
  enforce its pre-acquired lock contract without duplicating business policy.
- Remove the release trigger entirely: rejected because exact witness
  advancement must remain transactionally coupled to successful release DML,
  including guarded direct writes.

## Verification

- PostgreSQL regression: raw release and witness DML without owner fences is
  rejected.
- PostgreSQL regression: canonical insert/update/delete reserves activation
  and witness locks first and advances the witness exactly once.
- PostgreSQL contention regression: a busy witness relation rejects owner
  admission before any release row is locked.
- SQLite release/witness trigger regressions remain valid under the serialized
  writer contract.
- Run the focused `rustok-modules` tests, PostgreSQL opt-in migration tests,
  and migration/ADR source verifiers. Runtime evidence remains pending until
  those checks execute on the exact integrated head.

## Consequences

Canonical owner methods acquire one additional relation mode and, for an
existing version, one exact witness row lock before the release tuple. This
may reject publication/yank/unyank during witness-table maintenance rather
than waiting while holding a release row. It removes trigger-owned lock
acquisition from the release mutation path and makes raw DML fail closed.
