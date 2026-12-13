# Durable Auth recovery email delivery

- Date: 2026-12-13
- Decision status: Accepted
- Implementation status: In progress
- Owners: Auth, Email, Events; server host composition
- Extends: [Durable side-effect recovery](2026-11-12-durable-side-effect-recovery.md), [Owner-local operations](2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md), [Account recovery revision](2026-11-26-auth-recovery-revision.md)
- Supersedes: None
- Superseded by: None

## Context

Recovery messages are currently best-effort supervised host tasks. SMTP
acceptance can be uncertain and a process restart can lose work. Retaining a
signed link or a plaintext recovery challenge in a replayable event would
create another credential store. Signing with a fresh lifetime on replay
would silently extend the original authorization.

## Decision

Begin with password reset and mailbox verification. Auth owns the admitted
intent, original exclusive expiry, account recovery revision and outcome.
A named consumer uses the existing host-selected Events runtime and Email
delivery port. Acceptance defines the target contract, not authority to select a new
consumer before storage, security and recovery verification.
The bounded purpose-specific signing primitive is independently useful on the
existing request path and is implemented first.

## Sources of truth and ownership

Auth owns credential issuance, eligibility and the durable intent and dispatch
settlement. Email owns template rendering and SMTP acceptance semantics.
Events owns transport and intake, not account recovery authority. Host
composition supplies the owner capabilities and the live Auth signing gate.

## Invariants

### Allowed states

Pending intent, admitted attempt, accepted by SMTP, cancelled, retryable
explicit refusal, terminal refusal, reconciliation required. Provider
acceptance does not assert mailbox delivery. Same intent and tenant produce the
same delivery correlation key.

### Forbidden states

No current or replayed operation may exceed the original deadline or target
a different account revision. No opaque challenge, JWT, credential MAC,
password hash, recipient or URL may appear in the event or attempt diagnostics.
No ambiguous SMTP outcome may be silently reset or replayed. No parallel
Email queue or direct Outbox/Iggy implementation.

## Non-goals

Email-change confirmation and previous-mailbox notifications are separate.
Their random challenge digest and previous recipient cannot be reconstructed
from the current account. Do not introduce a new token format, plaintext
secret storage, broker, general job framework or provider failover here.

## Data, transaction, and concurrency boundary

Persist a unique non-nil intent identity, tenant/user identity, purpose,
original recovery revision and expiry, locale and bounded attempt state in
Auth-owned storage. Admission and the opaque event must commit together. The
dispatch fence is committed before SMTP; fresh tenant/account/purpose,
revision, clock and signing eligibility must be checked at dispatch.
Use conditional transitions with a distinct attempt fence and reject stale
settlement. A proven pre-dispatch failure or explicit temporary refusal can
be retried within the original expiry and a bounded policy, maximum
five attempts with 30/60/120/240-second delays. No transaction spans SMTP.
Retention and operator recovery must retain the evidence for uncertain
attempts; do not delete or reset them merely because a lease expired.

The Auth migration owns `auth_recovery_email_intents`: immutable identity,
subject, purpose, revision, locale and original exclusive NumericDate expiry
(all temporal columns are integer Unix seconds), with at most five attempts.
The attempt ordinal is the monotonic settlement fence; every owner CAS is
scoped by tenant, intent, expected state and expected ordinal. Pending starts
at zero. A new attempt increments the ordinal exactly once before dispatch.
A settled attempt records its latest start/outcome time; an explicit retryable
refusal records the next eligible time (strictly before expiry). The storage
shape alone does not authorize dispatch or retry. The owner must prove
current eligibility under the tenant/user admission locks and preserve the
original deadline on every attempt. Expired pending/retryable work cancels;
an abandoned admitted attempt requires reconciliation, even after expiry.

The composite subject FK deliberately restricts hard deletion while intent
rows remain. Before enabling any writer, integrate Auth user/tenant hard-delete
admission and retention: cancel undispatched work, remove only policy-eligible
settled rows and retain unresolved dispatch evidence until reconciled. Never
use cascade deletion to erase an uncertain attempt. Reconciliation must record
operator evidence before a new attempt can be authorized. The additive storage
migration rejects destructive rollback while any intent exists. Operator and
retention paths are not implemented yet.

## Context dimensions

Tenant and subject come from the admitted Auth intent, not an event-supplied
mailbox or caller override. Locale is captured at admission and resolved using
the supported template policy. Trace identifiers are nonsecret. The original
deadline uses the Auth-approved clock; currency and timezone are not inputs.

## Events and projections

The additive sealed version-1 event `auth.recovery_email.requested` carries
only `intent_id` (a non-nil UUID). Tenant scope is the canonical envelope
scope; envelope identity is the intent UUID. Actor and causation are absent for this owner admission fact, including
anonymous password reset. Admission uses the existing
transactional Events publisher; the event requires acknowledged local module
consumption. A duplicate envelope is a wakeup for the same intent, never a
new attempt. Publish once at admission. Events delivers the initial wakeup,
but owner retry timing cannot be represented by the standard Outbox failure
budget or by holding an Iggy cursor open. The Auth consumer therefore
acknowledges after a confirmed owner claim observation or settlement even
when the intent has a future retry or an in-flight attempt. An explicitly
bound, supervised owner recovery pass reads the **same** intent table,
selecting due retryable work, abandoned attempts, and pending intents not
processed by Events within 30 seconds (or at expiry). It uses the same owner
claim/settlement and delivery adapter, not a second queue, broker, event
republish or transport retry ledger. Selection is only a hint; owner CAS
and corroborated time remain authoritative. The binding requires both the
listener and the recovery pass; neither is selected by default. No
projection or transport receipt grants credential issuance or SMTP retry
authority. The consumer resolves current
eligibility through Auth; never read the transport journal as business state.

## Failure semantics

Preserve generic password-reset responses and existing rate limits. Cancel
expired or changed account state. A disabled sender is not SMTP acceptance.
Timeout after dispatch, crash after the fence or lost SMTP acknowledgement
requires reconciliation unless the owner proves no external effect. A
pre-dispatch temporary failure may retry only while eligible. Permanent
refusal settles terminally.

## Migration and cutover

First implement absolute-expiry signing without changing JWT claims. Next
implement the accepted Auth storage/event contract and consumer; verify
PostgreSQL and the real SMTP boundary before selecting the durable path.
Retain the existing best-effort sender until that admission, then remove the
parallel sender for the migrated purposes. No backfill of already lost
in-memory work. Email-change delivery requires a separately reviewed secret
and immutable recipient reference contract.

## Alternatives considered

Persisting rendered messages or raw tokens would expose credentials through
storage and replay tooling. Reissuing with a new TTL changes authority.
Blind retry on timeout risks duplicates. A generic Email queue duplicates
Events infrastructure and transfers Auth policy into the transport owner.

## Verification

Prove original absolute expiry, purpose isolation, live signing admission,
revision invalidation, duplicate events, independent PostgreSQL connections,
restart on both sides of the fence, temporary and permanent refusal, disabled
transport, lost acknowledgement, sanitized diagnostics and unchanged public
response semantics. Bounded-signing source regressions are authored; full
compilation and runtime evidence are pending.

## Implementation checkpoint (2026-12-13)

The additive Auth storage migration and SQLite constraint regression are
source-authored. The sealed event and Auth-owned transactional admission
service are implemented in source: tenant and user fencing, original revision
and deadline, exact write-once publication and atomic settlement. Purpose TTLs
are Auth-owned. No production caller selects the service yet; consumer,
operator settlement and retention integration are pending. The owner dispatch
state service now implements scoped claim/settlement CAS, monotonic ordinals,
strict backoff/expiry, and quarantine for an admitted attempt observed after
60 seconds or expiry. This horizon grants no takeover authority. A late
settlement of a quarantined fence is refused; operator reconciliation remains
required. Consumer composition and the final signing/SMTP eligibility gate
are not implemented by these state transitions. A candidate acknowledged
Auth listener and server EmailDeliveryPort adapter are now source-authored;
AuthModule registers only on explicit host binding, not supplied by the
production composition. The adapter reuses bounded signing and current account
checks, stable intent correlation and existing templates. Standard Outbox
retry exhaustion precedes the Auth backoff horizon. The owner recovery
refinement below addresses that mismatch in source; its runtime evidence is
required before selecting the binding. No new queue and no production cutover. The additive attempt-guard
migration rejects state reset, skipped or premature claims, noncanonical
backoff and destruction of unresolved evidence at the database boundary.
Reconciliation cannot be reset through ordinary DML; an explicit evidence-
bearing operator contract is still required. Terminal deletion remains subject
to future Auth retention policy. The event
schema digest must be regenerated by the canonical Rust generator, not
hand-edited or bypassed. Compilation, migration execution and runtime evidence
are pending. Existing request paths remain unchanged until the cutover gates
are met.

## Consequences

Auth recovery becomes restart-safe only after the durable consumer cutover.
Operators must be able to reconcile uncertain SMTP outcomes. Existing
credential verification rules remain authoritative; no provider exactly-once
guarantee is claimed.

### Retry ownership refinement (2026-12-13)

The standard Outbox failure budget can expire before owner backoff and an
unacknowledged Iggy cursor can block unrelated deliveries. The owner recovery
pass above resolves this without changing either transport or their ordinary
retry/DLQ policy. It is justified by the named Auth recovery effect and uses
no derived storage or additional index. The bounded keyset scan advances on
failure, restarts after end, and uses the retained owner row as the only
recovery authority. Candidate startup/shutdown/readiness composition is
source-authored; binding, real PostgreSQL query-plan/throughput and crash
verification, canonical digest, retention and operator reconciliation remain
cutover gates. The earlier relay-only retry assumption is superseded by this
narrow refinement; existing production request paths are unchanged.

### Terminal operator reconciliation refinement (2026-12-13)

The initial operator contract deliberately permits terminal closure only,
not manual resend. SMTP has no dependable remote attempt fence. A deployment-
authorized operator must correlate restricted external evidence to the exact
intent and ordinal, attest confirmed SMTP acceptance or confirmed nonacceptance
and prior sender quiescence, and supply operator/evidence UUIDs. Nonacceptance
closure additionally requires original expiry. An unresolved outcome remains
quarantined. The evidence and original quarantine timestamp are retained on
the owner row; exact replay returns the same receipt, no new dispatch is
permitted. An ordinary fresh recovery request is required for a new intent.
Operator UUID is attribution, not authentication; the deployment operator
boundary must provide access control and preserve the referenced evidence.
No raw SMTP response, recipient, URL or credential is stored. Retention must
use the later reconciliation/settlement timestamp. Source implementation
and regression authored; candidate deployment CLI composition is now present.
The CLI requires exact IDs, ordinal, typed decision, confirmation, and a
sender-quiescence attestation for nonacceptance. It cannot authenticate the
operator or verify SMTP evidence from those IDs alone; access control and
custody are deployment requirements. Runtime verification remains pending.

### Retention and physical deletion refinement (2026-12-13)

Use the existing Auth artifact retention worker, not a new cleanup scheduler.
Expired undispatched intents are cancelled, never directly deleted. Terminal
intent rows remain for at least 30 days after the latest of original expiry,
settlement and reconciliation, using conservative corroborated clock cutoff.
An additional database-time guard refuses premature terminal deletion.
Admitted/uncertain attempts survive retention; reconciliation remains required.
Existing administrative user deletion is deactivation, not physical deletion.
A physical user or tenant DELETE refuses all retained recovery intents; it
must not implicitly cancel them in a transaction that subsequently rolls back.
Deactivate first, allow owner cancellation/recovery and retention, then retry
physical deletion. PostgreSQL parent fences require complete visibility and
NOWAIT locks; SQLite retains explicit parent fences and composite RESTRICT.
No new tables or indexes. Late replay after retention never recreates intent
or sends mail; missing owner state remains a fail-closed delivery refusal
(potential operator-visible transport DLQ). Runtime verification pending.

A newly inactive tenant/account, changed recovery revision or verified mailbox
is also an immediate owner-recovery candidate (without waiting for retry due
or initial wakeup grace). Candidate selection is not a cancellation decision;
the locked owner claim still checks current eligibility. No physical deletion
is performed by the recovery scan. Regression source covers this staged
cancellation and the actual SQLite retention/parent guards.
