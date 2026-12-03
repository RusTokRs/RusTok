# Monotonic account recovery revision

- Date: 2026-11-26
- Decision status: Accepted
- Implementation status: In progress
- Owners: Auth; platform user schema
- Extends: [Canonical JWT claims](2026-11-25-jwt-canonical-claims.md)
- Supersedes: None
- Superseded by: None

## Context

An email or status can return to its former value while an old reset or
verification link remains signed and unexpired. Password-hash and mailbox
comparison alone cannot distinguish the earlier account state.

## Decision

Add a nonnegative signed 64-bit recovery revision to the platform users row,
initialized to zero. PostgreSQL and SQLite triggers advance it atomically on
changed email, password hash (including login rehash), status, tenant, or
removal of mailbox verification. Initial verification, profile writes and
exact no-ops do not change it. Overflow fails closed. The SQLite fixture
trigger writes the successor in the same statement transaction; application
issuers use newly inserted or freshly selected user snapshots, not a stale
UPDATE RETURNING revision. The database is trusted; this does not protect
against application-store rollback, row replacement with a reused UUID,
or hostile database administrators.

The Auth server's reset and verification JWT subjects carry canonical
non-nil user ID, decimal revision and normalized email. Reset additionally
retains the password-hash MAC tag. RS256, the purpose rings and existing
MAC root remain unchanged. No legacy subject reader. Confirmation compares
tenant, user, email and revision under the existing user mutation lock and
uses the revision in the conditional write. Only active users may verify
or reset. Repeated verification is idempotent in the same revision.
Successful reset changes the hash and hence advances the revision.

Reset, verification and successful email change verify the retained account
authority by a fresh read inside the owner transaction after the outbox
writes. Reset expects exactly one revision advance and the new password
hash/epoch with cleared lockout; verification expects the same revision and
exact verification timestamp (including idempotent confirmation); email
change expects one revision advance and the new verified mailbox. Other
credential authority fields must remain unchanged. Normalize newly written
timestamps to database precision only. Email-change consumption must leave
no row for the digest, including after the successful outbox write. A
mismatch aborts the transaction; it is not an uncertain outer commit or
permission to replay. SQLite fault-injection regressions for reset,
verification and email-change challenge reinsertion are authored, unrun.

The same revision also governs stored email-change challenges. Issuance
compares the pre-reauthentication snapshot with the locked user and stores
its current revision. Confirmation compares the stored revision with the
locked user, in addition to existing mailbox and password-change timestamp
checks. Legacy pending challenges have no trustworthy issuance revision and
are removed by the Auth migration; a missing revision is never accepted.
The migration also clears pending challenges on schema down rather than
converting them into legacy credentials.

A new request may reclaim a foreign reservation for its exact tenant/mailbox
if it is expired or no longer matches its owner's recovery state. Reclamation
locks the previous owner and re-reads the exact challenge, then commits before
the requester is locked. Live reservations remain protected by the unique
index; a replacement after reclamation may still require issuance retry.
Broad expiry cleanup belongs to retention, not the request transaction.

Reset, verification, email change and invite acceptance recheck their
applicable credential deadlines immediately before requesting commit, after
transactional writes and outbox publication. Expiry at that observation
rolls back the entire transition. Authenticated email-change confirmation
also binds the original host-admitted direct-session credential, checking
the recovery revision under the user fence and the original access deadline
against the locked session's effective lifetime at admission, transition and
pre-commit boundaries, including challenge-consuming error paths. Issuance
uses the same direct-session proof. Authenticated failure cannot downgrade to
token-only confirmation; the separately supported unauthenticated challenge
path does not require a bearer credential. Invite acceptance checks both signed and persisted
ledger expiry. This is an application observation, not a database commit-time
deadline guarantee or protection against wall-clock rollback.

Invite acceptance also verifies the exact reserved receipt before linking
the user and after both outbox writes. It re-reads the unchanged issuance
ledger and checks the new account against validated input and exactly one
tenant-scoped target role membership, without acquiring new row fences.
Administrative account creation uses the same final account/role check.
A missing or rewritten receipt or membership aborts the owner transaction.
Administrative password/email/status replacement also verifies expected
account authority after outbox writes, comparing the original locked
predecessor with the final row and expecting one revision advance for a
compound identity update. No new identity lock is taken after reserving
the durable RBAC generation. Source regressions for lost administrative
membership and missing/changed invitation receipt are authored, unrun.

Invitation issuance also stores the locked issuer's account recovery revision
in its issuance ledger. Acceptance requires the same active tenant/user and
revision under the issuer mutation fence. Deactivation/reactivation, mailbox
changes, password replacement or rehash and removal of mailbox verification
therefore invalidate outstanding invites from that account. The Auth migration
marks all unconsumed, unrevoked legacy invitations revoked rather than guessing
their original epoch; accepted consumption records and existing revocation
timestamps remain intact. Schema down revokes unconsumed invitations before
dropping the binding. No new wire claim or public DTO field is required.

The revision does not govern direct session or OAuth lifetime, or the
invitation issuer's RBAC delegation history. Membership, role-grant and
module-policy ABA need owner-defined authority epochs separately. Existing
credential revocation and email-change request cleanup remain authoritative.

## Sources of truth and ownership

The platform user row owns the durable recovery epoch. Auth issues proof claims and compares
them to that epoch at credential use.

## Invariants

A covered identity or credential change advances the epoch in the owner write. A caller cannot
turn an old proof into a current one by restoring a prior value.

## Non-goals

This fence does not substitute for JWT verification, session revocation or mailbox proof.

## Data, transaction, and concurrency boundary

Lock the subject while verifying the captured epoch and applying the guarded credential
mutation. The user-row trigger shares that transaction.

## Context dimensions

Bind tenant, user and the closed credential purpose. Email changes retain their separate mailbox
and request identity checks.

## Events and projections

The epoch is stored authority. Read models and cached user values may not authorize password
reset or email verification.

## Failure semantics

An old or absent epoch rejects the proof. Reissue credentials using the current user state.

## Migration and cutover

Stop old Auth binaries, apply the platform and Auth migrations, then deploy the new
reader and issuer together. Outstanding pre-cutover links require a fresh
request. Do not downgrade or restore the application store to bypass the
revision; schema down is for disposable rollback verification only. Existing
users, sessions and OAuth grants are not deleted by migration.

Verify fresh/incremental PostgreSQL and SQLite, no-op writes, mailbox/status
ABA, password rehash, simultaneous confirmation and rollback. Source
regressions are unrun; no deployment readiness is claimed.

PostgreSQL Auth migration 000007 also protects invite issuance, invite
consumption and email-change request FK references with nonblocking parent
locks, rejecting missing/invisible or contended parents. Nullable user
SET NULL cascades do not discover a new parent; no recovery revision is
advanced by a pure FK fence. Existing recovery and invitation authority
checks remain mandatory. Contention requires a fresh transaction. Source
regression authored; runtime and other cross-owner ordering remain open.

## Alternatives considered

Comparing only the current email or password digest admits a restored value. An Auth-local
shadow counter would miss platform user writers.

## Verification

Check covered writes, no-op updates, restored email/address values, and stale proof refusal
under the lock on both supported backends.

## Consequences

Security-sensitive user changes invalidate older outstanding links even when the visible account
data later matches.
