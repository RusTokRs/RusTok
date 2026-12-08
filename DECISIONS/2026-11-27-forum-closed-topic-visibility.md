# Forum closed-topic visibility and lifecycle semantics

- Date: 2026-11-27
- Decision status: Accepted
- Implementation status: Implemented
- Owners: `rustok-forum`
- Extends: None
- Supersedes: None
- Superseded by: None

Related: `forum-logic-review-2026-11-27.md` (finding G1)

## Context

A logic review surfaced an apparent inconsistency in how `Closed` topics behave
across read, list, and write surfaces. This document records the intended
semantics so the behavior is documented rather than treated as an accidental
gap.

## Decision

`TopicStatus::Closed` is a **publication-state** value, distinct from the
soft-delete tombstone (`deleted_at IS NOT NULL`, which also drives `status =
Archived`). The two are orthogonal:

| Surface | `Open` | `Closed` | `Archived` (deleted) |
|---|---|---|---|
| Storefront topic list | visible | hidden | hidden |
| Storefront topic detail | visible | hidden (404) | hidden (404) |
| Owner topic list | visible | visible (owner only) | hidden |
| Owner topic detail | visible | visible | visible (restore target) |
| Votes / edits by owner | allowed | allowed | blocked |
| New replies / reply restores | allowed | blocked | blocked |

Rationale:

- The storefront only lists `Status == Open` topics
  (`topic.rs` list storefront path, `topic_visibility.rs`,
  `read_model_owner.rs`), so `Closed` topics are intentionally not surfaced to
  anonymous or storefront readers.
- The owner list (`topic_owner_read_condition`,
  `read_model_owner.rs`) and owner detail read intentionally surface `Closed`
  topics to their author, so an author can still see and manage a topic they
  closed.
- `enforce_topic_engagement` (`topic_engagement_guard.rs`) permits votes,
  edits, and reply updates on `Closed` topics, but blocks `CreateReply` and
  `RestoreReply`, matching the documented "closed ⇒ no new replies" contract.

## Consequences

**Correction (2026-12-08):** storefront visibility and persisted owner aggregates
are different contracts. The canonical database guards (migrations 45 and 46),
ordinary close/reopen/archive commands and counter reconciliation count all
non-deleted, non-archived topics, including Closed and Pending, and their approved
replies. Viewer-visible storefront counts are selected separately. Historical
imports must obey the same persisted invariant: Closed retains the provisional
contribution; Archived releases both category counters and reconciles all
affected authors, while retaining its own approved-reply count. This replaces the
earlier import-only interpretation of finding E1; the visibility decision is unchanged.

## Open product decisions (not changed here)

- A future change to the persisted count definition would require a separate
  product decision, migration and all writer/read/reconciliation paths to change
  together; this correction retains the deployed non-archived invariant.
- Author self-close/self-lock remains explicitly out of scope per
  `2026-11-02-forum-remove-unwired-closing-and-digest-settings.md`.

## Sources of truth and ownership

`rustok-forum` owns topic status, tombstones and engagement admission. Storefront
lists and category counters are derived views, not alternative lifecycle owners.

## Invariants

Closed is distinct from deleted. Storefront reads exclude Closed; author reads
retain it. New replies and reply restores reject Closed parents.

## Non-goals

No new status, self-close command or general counter redesign is introduced.

## Data, transaction, and concurrency boundary

This documents existing lifecycle boundaries; it adds no schema or lock.
Import finalization reconciles the temporary Open contribution in its existing
transaction. Existing engagement guards retain responsibility for write checks.

## Context dimensions

Tenant and principal determine owner access; storefront audience gates remain
mandatory. Locale affects content rendering, not status. Channel visibility is
an additional independent gate. Currency/timezone are not applicable.

## Events and projections

No event contract changes. Existing lifecycle transactions own counter updates;
stored category/member counts must not retain a temporary Open import contribution
when the final state is Archived. Historical counter repair is not added here.

## Failure semantics

Storefront reads hide non-public topics; engagement guards return the existing
typed closed/archived errors. This decision adds no degraded-access fallback.

## Migration and cutover

No schema migration or status reinterpretation. Existing rows retain their
status. The import counter correction applies at finalization, not retroactively.

## Alternatives considered

Treating Closed as publicly readable but reply-disabled would change the current
storefront contract. Treating it as a tombstone would break owner management.

## Verification

Source inspection covered visibility and engagement guards and import counter
finalization. Node/Python source checks ran for the original review only. The
2026-12-08 correction adds a SQLite regression for distinct authors and closed,
pending and archived imports; compilation and database-backed checks are unrun.
