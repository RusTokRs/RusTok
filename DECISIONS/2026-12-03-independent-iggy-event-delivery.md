# Independent Iggy publication and module delivery

- Date: 2026-12-03
- Decision status: Accepted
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
Iggy owns delivery positions and persistent broker-cursor primitives.
`rustok-events-module` owns the acknowledged module-dispatch adapter, its
module-completion receipt, and the opaque contract-delivery/poison facade.
That module-completion receipt is separate from each projection owner's durable
evidence and replay safety for its domain side effects. Core owns acknowledged
listener invocation. The server composes the producer, opens and attaches
consumer cursors after owner-specific retention preparation, and owns host
lifecycle.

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

Module completion also records a digest of the verified wire envelope with its
group, route, topic and first broker position. This evidence survives source
retention. Once the source has been pruned, an exact redelivery on that route
and partition can advance the cursor at or beyond the saved offset. The consumer
leaves the offset pending when the evidence is absent or disagrees with the
received event.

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
The server performs the first initialization during a controlled restart after
operators have drained and stopped the old publishers. Worker startup opens
all topic cursors and registers their obligations before starting the
broker-only relay. Later starts verify the saved group and its offset floor
without recapturing the broker tail. A topic error leaves the position intact
and marks the delivery worker unready until it can reopen the cursor.
Moving to a different admitted broker route requires draining the existing
groups' handler and cursor obligations. The server gives the new route its own
group and preserves the saved group and offsets on earlier routes.

Both managed relay entry points preflight pending route bindings. A mismatch
stops startup before any delivery attempt and identifies the original route.
The paused cutover has a stricter SQL check. It rejects failed source events
and pending events with a claim, retry, checkpoint, or dispatch history.
Fresh, unbound pending events may wait for the new route.

Iggy captures an explicit boundary for each paused group and topic on the
admitted route, including the partition incarnations and their tail offsets.
After verifying old-route completion, the coordinator can apply that saved
boundary while publishers and group workers remain paused. Offsets already at
the target are accepted during retry, conflicting offsets stop initialization,
and an empty partition remains without a stored offset. The initializer joins
the group through a dedicated connection and commits the checkpoint from an
exact broker poll. The Outbox owner stores all topic boundaries with the
source route, target route, and group before committing the initial offsets.
After readback on every topic it checks the Outbox drain again and commits
the initialized state. A failure at either database commit leaves the
existing workflow recoverable under the same paused transition. Switching to
local delivery requires completing the existing Iggy obligations first.
Iggy module consumers register handler and cursor obligations for the exact
broker-only relay route. Retention, ACK admission and subscription retirement
match that scope against each source event's durable route checkpoint.
Completed events without that binding remain eligible for their existing
retention policy. Existing route-independent subscriptions retain their
original scope.

## Alternatives considered

An in-memory task after broker publication loses its obligation if the process
exits. Running another local delivery queue duplicates Iggy work. Removing the
atomic Outbox append creates a gap between committing business state and
publishing its event.

## Verification

The offset initialization regression passes with external and bundled Iggy
0.10. It covers empty partitions, offset zero, stale boundaries, partial
initialization, a conflicting cursor, and receipt of the first new event.

The persisted cutover regression passes with Iggy 0.10 and both SQLite and
PostgreSQL 18. It interrupts the SQL completion write after the cursor commit,
resumes the saved boundary, and delivers the first new Outbox event by UUID.
It also covers first start, preserving offsets beyond the saved boundary on
restart, and blocking the local route while Iggy receipts remain pending.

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
