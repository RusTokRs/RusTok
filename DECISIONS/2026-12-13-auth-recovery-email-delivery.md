# Durable Auth recovery email delivery

- Date: 2026-12-13
- Decision status: Proposed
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
delivery port. This proposal is not authority to enable a new event consumer
until the storage, security and recovery contract is accepted and verified.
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
be retried within the original expiry and a bounded policy, proposed maximum
five attempts with 30/60/120/240-second delays. No transaction spans SMTP.
Retention and operator recovery must retain the evidence for uncertain
attempts; do not delete or reset them merely because a lease expired.

## Context dimensions

Tenant and subject come from the admitted Auth intent, not an event-supplied
mailbox or caller override. Locale is captured at admission and resolved using
the supported template policy. Trace identifiers are nonsecret. The original
deadline uses the Auth-approved clock; currency and timezone are not inputs.

## Events and projections

The proposed typed event carries only an opaque intent identifier and
nonsecret routing context. No projection or transport receipt grants
credential issuance or SMTP retry authority. The consumer resolves current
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
accept and implement the Auth storage/event contract and consumer; verify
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

## Consequences

Auth recovery becomes restart-safe only after the durable consumer cutover.
Operators must be able to reconcile uncertain SMTP outcomes. Existing
credential verification rules remain authoritative; no provider exactly-once
guarantee is claimed.
