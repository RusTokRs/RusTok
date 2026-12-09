# Forum route disclosure follows the current deletion generation

- Date: 2026-12-09
- Status: Accepted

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

## Consequences

Migration 49 changes primary and foreign keys in a maintenance window, preserving
old rows as generation one. Older writers must be stopped before migration.
Downgrade is refused once multiple generations exist; a lossy collapse would
destroy historical evidence. Source regressions exist for repeated deletion
and restored-then-merged sources; maintainer execution is pending.
The read recheck is not a lock held across HTTP or external effects.
