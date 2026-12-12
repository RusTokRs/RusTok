# Forum route disclosure follows the current deletion generation

- Date: 2026-12-09
- Decision status: Accepted
- Implementation status: In progress
- Owners: rustok-forum
- Extends: [Topic restoration](./2026-11-26-forum-topic-restore-solution-replay.md)
- Supersedes: None
- Superseded by: None

## Context

FORUM-24J sealed anonymous visibility and channel scope in an append-only
snapshot keyed only by topic. The later topic restore lifecycle permits the
same identity to become active, change audience, and be deleted again. A
different second snapshot was rejected, while an old public snapshot could
remain eligible after restoration.

## Decision

- Keep the existing Forum-owned snapshot and channel tables. Extend their
  identity with a positive deletion generation; existing rows are generation one.
- Each successful delete appends exactly one new generation in the existing
  locked owner transaction before the topic becomes deleted. Never mutate
  earlier snapshots, nor reuse their channel lists for the next deletion.
- Only a currently deleted topic's latest generation can authorize gone
  disclosure; missing, private or channel-denied snapshots fail closed.
  Recheck the active generation after reading its sealed channels.
- The immutable URL alias records historical ownership, not perpetual deletion.
  Restoration and later merge use current canonical route resolution. A source
  can reuse its own historical gone or self-rename key, never another owner's
  key or an inconsistent merge destination.

## Sources of truth and ownership

Forum owns topic lifecycle state, deletion snapshots and their sealed channel
lists, and canonical route aliases. Public transports consume the owner's
disclosure decision.

## Invariants

Each successful deletion creates exactly one generation. Earlier snapshots
and channel lists remain immutable. A gone response requires a currently
deleted topic and an eligible snapshot from its latest deletion generation.
An alias remains bound to its recorded owner.

## Non-goals

Changing Forum audience policy or the public route API is outside this decision.

## Data, transaction, and concurrency boundary

The locked topic deletion transaction appends the generation and its channel
scope before marking the topic deleted. Route resolution rechecks the current
generation after reading its sealed channels.

## Context dimensions

The owner evaluates the requested tenant and channel against the current
deletion generation's anonymous visibility and sealed channel scope.

## Events and projections

Route disclosure reads Forum's owner state and its deletion snapshot through
the existing route decision. This decision introduces no event type.

## Failure semantics

Missing, private or channel-denied snapshots fail closed. A generation that
changes during the read cannot authorize a gone response.

## Migration and cutover

Migration 49 changes primary and foreign keys in a maintenance window.
Stop older writers before migration. Existing rows become generation one.
Downgrade is refused once multiple generations exist because collapsing
them would destroy historical evidence.

## Alternatives considered

Keeping a single immutable row per topic prevents recording a later deletion
with a different audience. Replacing that row erases the earlier evidence.

## Verification

Regression sources cover repeated deletion and restored topics that later
rename and merge. Maintainer execution is pending.

## Consequences

Historical evidence survives restoration. Each subsequent deletion adds a
snapshot and its channel scope. The read recheck only covers route resolution.
