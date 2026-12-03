# Independent Iggy publication and module delivery

- Date: 2026-12-03
- Decision status: Proposed
- Implementation status: In progress
- Owners: rustok-events, rustok-outbox, rustok-iggy, rustok-core, apps/server
- Extends: [Global event delivery profiles](./2026-07-23-global-event-delivery-profiles.md) and [Acknowledged local root-event delivery](./2026-11-18-acknowledged-root-event-delivery.md)
- Supersedes: None
- Superseded by: None

## Context

The server `outbox_iggy` relay holds its dispatch slot after the broker has
accepted a message. The slot is released only after the matching local module
handlers have finished and the SQL acknowledgement has committed. The relay
also gates publication on tenant cache readiness and artifact projection.
Handler latency consumes producer capacity. Removing those effects from the
relay requires an independent durable receive and acknowledgement boundary.

## Decision

Keep the single-node `outbox` profile with its existing acknowledged local
delivery. In the `outbox_iggy` profile, settle the relay attempt after confirmed
broker acceptance under the pinned route. Consume published events through
persistent Iggy cursors with the existing module listener registry as the
handler dispatcher. Successful module delivery advances its own consumer
position. Root and sealed event envelopes retain their existing wire identities.
Bundled and external Iggy use the same consumer and publication contracts.

## Sources of truth and ownership

The publishing owner and its transaction own the business fact. Outbox owns
the atomic append, publication attempt, retry schedule, and retention hold.
Iggy owns delivery positions. Each projection owner owns durable completion
and replay safety for its side effects. Core owns acknowledged listener
invocation. The server composes the producer, consumer, and host lifecycle.

## Invariants

### Allowed states

- Broker publication can complete while a consuming projection is pending or
  retrying. Producer health and consumer progress have independent signals.
- A registered handler can recognize a prior durable result after restart and
  acknowledge the same delivery without repeating its business effect.
- A live registry may skip an event outside its handler contract. Required
  module-delivery families remain pending until the intended handlers are admitted.

### Forbidden states

- Advancing the consumer position before its required effects reach a durable
  terminal result, or skipping unknown offsets after a retention gap.
- Activating broker-only publication before the consumer is registered and can
  recover every event for which it accepts responsibility.
- Rewriting an existing Outbox route or checkpoint to make it appear compatible
  with the new acknowledgement contract.

## Non-goals

The delivery profiles, connector installation, publisher APIs, and event wire
schemas keep their current public shapes. The proposal makes no assumption
about which component limits throughput in a given deployment.

## Data, transaction, and concurrency boundary

The owner mutation and Outbox append still share one SQL transaction. After
commit, the publisher keeps the same event UUID through broker confirmation,
ambiguous failures, and SQL acknowledgement. The module consumer holds the
Outbox source using the existing durable consumer registration until required
effects have completed. Its terminal evidence is persisted before committing
the exact broker offset on the receiving cursor. The consumer must distinguish
duplicates, missing broker history, and outstanding work. Where broker history
has expired, recovery uses retained exact envelopes and owner receipts under an
explicit paused-consumer recovery procedure.

Outbox consumer receipts are deleted with their source rows. The module result
and the Iggy cursor use distinct Outbox consumer obligations, registered together.
Module completion persists the first receipt atomically with the exact event,
admitted route, topic, partition, and broker offset before committing the cursor.
Confirmed cursor commit releases the second hold and removes the pending position
in the same SQL transaction. A crash before the commit can replay with the saved
module result and exact retained source. After a crash following the broker commit,
startup and bounded reconciliation can release the hold using the stored offset
for the same group and admitted partition. The group is dedicated to the delivery
worker. Group resets, topic replacement, and manual offset changes require a
paused route and explicit reconciliation before resumption.

## Context dimensions

The route and consumer groups are deployment-wide. Tenant ownership,
partitioning, correlation, policy and trace metadata follow the validated
event and remain unchanged. Process-local cache effects must reach all
required replicas through the existing owner invalidation and reconciliation
mechanisms before their synchronous relay prerequisite can be retired.

## Events and projections

Consume the topics addressed by the producer, distinguishing root, sealed,
and remote-only facts through the canonical envelope and listener contracts.
Preserve artifact projection freshness via a durable consumer result. Verify
the tenant and Pages cache invalidation contracts independently of broker
position, including replica-local effects and restart reconciliation.

## Failure semantics

Publish errors follow Outbox retry and DLQ policy. Consumer processing failure
retains the broker position and the Outbox hold. Invalid wire records require
durable poison handling before advancing a cursor. Required projected state
must remain observable as unavailable or behind while recovery is pending.

## Migration and cutover

Add and verify the persistent consumer before switching the route. Establish
its initial offsets under a controlled producer quiescence and prove the
drain boundary against complete prior delivery evidence. Old pending work and
replayable DLQ entries must complete under their pinned prior route or be
explicitly reconciled before the switch. Assign a distinct route identity to
the new producer contract. Persist cutover evidence for restart and rollback.
The existing ADRs govern executable behavior while this proposal is pending.

## Alternatives considered

An in-memory task after broker publication loses its obligation if the process
exits. Running another local delivery queue duplicates Iggy work. Removing the
atomic Outbox append creates a gap between committing business state and
publishing its event.

## Verification

The isolated relay and consumer regression passes against external Iggy 0.10
with PostgreSQL 18 and bundled Iggy 0.10 with SQLite. With one allowed dispatch
slot, a second event reaches the broker while the first consumer effect is
blocked. The test then interrupts SQL settlement after the real cursor commit
at offset zero and verifies that startup releases the hold, retention prunes
the first source, and the same handler completes the second event once.

Capture the current relay baseline through `rustok_outbox_iggy_stage_duration_seconds`.
Verify the same independence through the server worker lifecycle and confirm
that offsets, retention holds and pinned route history converge during
cutover. Test startup, quiescence, replay, required sealed consumers, raw poison
handling, and cache effects on both Iggy modes. A controlled PostgreSQL and Iggy
run must cover the route switch and event-ID continuity.

## Consequences

Publication progress becomes independent of projection latency. Projection
readiness, backlog, and recovery require their own operational evidence. The
producer keeps transactional capture, at-least-once retry, and bounded
admission.
