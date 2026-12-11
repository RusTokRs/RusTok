# Opt-in email for Forum mentions

- Date: 2026-12-06
- Decision status: Proposed
- Implementation status: In progress
- Owners: rustok-notifications, rustok-email, rustok-auth, rustok-forum
- Extends: [Durable side-effect recovery](./2026-11-12-durable-side-effect-recovery.md), [Owner-local operations](./2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md)
- Supersedes: None
- Superseded by: None

## Context

Forum already publishes committed mention facts. Notifications materializes an
authorized in-app item and has tables for preferences and delivery attempts.
Email owns the SMTP adapter. The first external channel needs explicit consent,
fresh authorization and recovery when the provider outcome is uncertain.

## Decision

Start with an email for a new Forum user mention after an eligible in-app item
commits. A recipient explicitly enables this exact email preference. The body
contains a localized generic message and a link to the authenticated
Notifications inbox from the tenant's resolved storefront. The linked page
uses the existing authorization checks when opening an item.

## Sources of truth and ownership

- Forum owns the mention relation, its source event and current target access.
- Notifications owns channel consent, the delivery intent, its attempt identity
  and the recorded outcome. The same owner operation manages consent in both
  web clients through their supported transports.
- Auth resolves the current eligible verified mailbox through an owner read
  contract. Profiles supplies the recipient's preferred locale and the tenant
  locale policy resolves its fallback. Channel supplies the current storefront
  origin. Email renders and submits the request to SMTP through its delivery
  port. Host composition supplies owner capabilities.

## Invariants

### Allowed states

Eligible work can move from pending through a fenced attempt to SMTP accepted,
cancelled, retryable refusal, final refusal or reconciliation required. SMTP
acceptance records the relay's acknowledgement. Mailbox delivery is beyond
that acknowledgement.

### Forbidden states

- A missing, inherited-only or revoked email preference cannot authorize a send.
- A previous enrollment cannot authorize replay under a new enrollment.
- Contact data, credentials, Forum titles and message text stay out of event
  payloads and durable attempt diagnostics.

## Non-goals

This change covers one immediate email channel. Digests, sender-defined
templates, SMS, push, provider failover and a generic task queue have separate
consumer and release requirements.

## Data, transaction, and concurrency boundary

Extend the Notifications preference contract with an exact Forum-mention email
enrollment record keyed by tenant and recipient. A dedicated record keeps
its generation and enrollment time independent of wildcard preference rows
that also control in-app and other channels. The enrollment record is the
consent authority for this channel. Keep attempts in the existing delivery table.
Track when the exact email enrollment begins so older mentions and deliveries
from a revoked enrollment remain ineligible. Compare enrollment and event
ordering using owner-authoritative persistence evidence. A timestamp from a
client or a replay's processing time cannot establish eligibility. Changing email consent preserves
other channel settings and their inherited defaults. Use a unique delivery
identity per tenant, inbox item and channel. Use the existing attempt row for
claim and outcome with conditional transitions and a unique attempt fence.

Recheck module enablement, exact consent generation, recipient privacy, current
Forum mention and target access, and the verified mailbox at dispatch. Commit
the dispatch fence before contacting SMTP. The fence defines the final local
admission point. A policy change observed before this point blocks dispatch.
An SMTP transmission already admitted can finish after a revocation. Once the
dispatch fence commits, a crash requires reconciliation unless the owner has
evidence that SMTP was never contacted. Database transactions remain local and
finish before the SMTP exchange.

## Context dimensions

The recipient and tenant come from the owner-scoped item. User preference writes
require the authenticated recipient. Authorization uses the current Forum
scope and tenant capability. URL origin comes from the resolved tenant
storefront, and trace context follows the existing worker and Email port.

## Events and projections

Consume the existing Forum mention fact and committed Notifications item.
Reuse existing module worker composition and the delivery attempt record.
The delivery attempt authorizes work independently of inbox counters or search.

## Failure semantics

Cancellation or changed eligibility before dispatch settles without sending.
A proven pre-dispatch failure or explicit temporary SMTP refusal may retry with
a bounded policy: five admitted attempts, 30/60/120/240-second backoff, one
stable delivery identity, a distinct fence per claim, and a persisted original
enrollment generation. Permanent SMTP refusals are terminal. A timeout or
transport error with unknown SMTP acceptance requires reconciliation and a
sanitized reason. Historical attempts without generation evidence are not
automatically replayable. Disabled email leaves existing in-app behavior available.

## Migration and cutover

Existing inbox entries and preferences retain their current behavior. Start the
email capability disabled and require an explicit enrollment after deployment.
Apply additive migrations for any required fields or constraints before
starting the delivery worker. Publish setup and recovery evidence before
enabling the capability for production tenants.

## Alternatives considered

Inline SMTP inside Forum writes would bind publication to provider latency.
Sending directly from the Notifications candidate finalizer would couple
external delivery to in-app processing and replay. Separate owner-managed work
uses the already persisted delivery attempt and keeps both transactions short.

## Verification

Use real PostgreSQL, independent worker connections and a controllable SMTP
endpoint. Exercise opt-in, opt-out and re-enrollment, mention edits or removed
visibility, locale fallback, verified-mailbox changes, duplicate events,
worker restart on both sides of the dispatch fence, SMTP acknowledgement loss,
and unchanged in-app availability. Verify equivalent consent read/write and
localized behavior in each mounted client.

## Consequences

The first external notification can be delivered and investigated independently
of the in-app inbox. Operators need a reconciliation path for ambiguous SMTP
attempts. Subsequent channels can use the same Notifications ownership when
their provider semantics have been established.
