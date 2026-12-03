# Dioxus draft recovery and conflict-safe multi-tab reconciliation

- Date: 2026-11-25
- Decision status: Accepted
- Implementation status: In progress
- Owners: Fly / Page Builder
- Extends: [Fly save fencing](./2026-11-24-fly-save-attempt-correlation-and-peer-write-fencing.md) and [Pages document save receipts](./2026-11-23-page-document-save-receipts.md)
- Supersedes: None
- Superseded by: None

## Context

The Page Builder already uses server revision checks and durable save receipts, and browser peer-write notifications are advisory. Those protections prevent a stale tab from silently overwriting a newer server revision, but they do not by themselves preserve an unsaved browser draft across a reload, lost connection, or full Dioxus remount. A single shared browser-storage key would also allow two tabs to overwrite each other's unsaved draft before either tab reaches the server.

The Dioxus host needs recovery without moving document ownership or authoritative persistence out of the consumer module. The Leptos and classic browser adapters must continue to use the same server revision and save-receipt contracts.

## Decision

1. Browser recovery is opt-in and scoped by a stable opaque host value derived from the authenticated tenant and actor. The value is not an email address or other direct identifier. Recovery keys also include a hash of the page identity.
2. Each editor mount writes under a separate writer identity. Every save uses a fresh immutable local-storage key containing that writer identity and a per-writer monotonic sequence. A record contains its base server revision and document, current draft document, format version, sequence, update time, and the exact storage keys from which this recovery lineage was derived. The reader selects only the latest record for each writer and ignores records superseded by a later recovered lineage. This prevents a reload/remount from treating the same tab's old and new draft as independent concurrent edits. If a tab is interrupted before older versions are pruned, those versions remain identifiable and are not merged as separate drafts. One tab cannot overwrite another tab's unsaved record or replace bytes another tab has already read.
3. On editor initialization, all records for the exact scope and page are read and reconciled against the latest server document:
   - JSON objects merge recursively by key.
   - Arrays of objects with unique stable `id` values merge by identity; independent changes can be combined without relying on array indexes. Independent insertions retain their original gap, and insertions whose anchors become incompatible after a reorder are conflicts.
   - Ambiguous arrays, simultaneous edits to the same scalar/value, deletion-vs-edit, and incompatible reorderings are conflicts.
   - A conflict never selects a winner. The editor becomes read-only and exposes the preserved local record JSON and conflicting paths.
4. A recovered merge is installed through a validated, undoable Fly snapshot command. It does not advance the server revision token. The next save therefore remains guarded by the normal server compare-and-set and idempotency receipt.
5. A successful save updates the recovery base from the exact submitted document snapshot, not from a later live editor state. Consumed records are removed only if their stored bytes still match the versions that were read. Because each write has an immutable key, a concurrent save creates a different key and cannot be deleted by a compare-before-delete cleanup of an older version. The current tab's records are removed only when the editor is clean.
6. The browser record limit is 2 MiB and a lineage may supersede at most 256 record keys. Fatal decode/identity/lineage errors preserve the unreadable records until explicit discard; transient write/cleanup errors remain retryable. The UI retains a manual JSON-copy path and an explicit discard action where the store is accessible. The host must not claim that recovery is durable when storage did not confirm a write.
7. Cross-tab unsaved drafts are reconciled on a reload/recovery boundary, not live-merged. BroadcastChannel notifications remain advisory; the server revision and save receipt remain authoritative.
8. The default file-backed SSR editor draft store uses a persistent per-user state directory and 30-day sliding retention. Container deployments must mount the configured directory persistently; multi-replica deployments must use a shared KV backend. File-backed mutations use native OS file locks held by the token's open file descriptor for the entire read-check-write operation. A stable `_locks/.guard.lock` serializes token-lock opens with cleanup; waiters close contended descriptors before releasing the guard, and `prune` removes only idle session and owner-cap lock files while holding it. The OS releases held locks on process exit, so there is no age-based stale-lock recovery. Per-owner capacity scans and the corresponding new-record write are serialized by a stable owner-key lock; evictions revalidate the record generation under its token lock. All writers sharing a directory must run this lock protocol; drain pre-upgrade writers before rolling out the change. The backing filesystem must propagate OS file locks.

## Sources of truth and ownership

The consumer module owns the authoritative document and server revision. Fly owns validated
draft recovery and the Dioxus host binds storage and scope.

## Invariants

Writer records are immutable and a recovery conflict never selects a winning draft. The
recovered snapshot cannot advance the server revision.

## Non-goals

Live co-editing, presence and continuous remote draft synchronization are separate capabilities.

## Data, transaction, and concurrency boundary

Browser keys are writer- and sequence-scoped. File-backed owner and token locks cover the
read-check-write boundary. Recovery cleanup compares exact previously read bytes.

## Context dimensions

Scope drafts by opaque authenticated tenant/actor evidence and hashed document identity. Dioxus
mounts have distinct writer identities.

## Events and projections

Peer notices are advisory. The authoritative save receipt and server revision remain on the
document owner.

## Failure semantics

Preserve unreadable or conflicting drafts for explicit recovery. A failed storage write cannot
become confirmed durability.

## Migration and cutover

Drain writers using the previous file lock protocol before sharing the upgraded directory.
Existing runtime save and revision contracts also apply to recovered drafts.

## Alternatives considered

A single mutable key lets independently mounted editors overwrite drafts. The per-writer
immutable lineage makes recovery and cleanup safe.

## Verification

Exercise multi-tab conflicts and non-overlapping edits, reload, lost acknowledgements, exact
cleanup and the mounted Dioxus and Page Builder flows described below.

## Consequences

- Hosts that do not provide a recovery scope keep the existing behavior and receive an explicit disabled status.
- The file backend keeps one stable directory-guard file and prunes idle per-token lock files safely. It does not remove a lock because its mtime is old; process termination is handled by the operating system releasing the descriptor lock.
- Local storage is same-origin storage and is not encrypted. Hosts should enable it only where browser-local storage of the editor document is acceptable.
- The 2 MiB ceiling is a deliberate fail-visible bound for localStorage. Larger documents require an IndexedDB-backed implementation rather than silently splitting or truncating a record.
- This is recovery and safe reconciliation, not collaborative editing. Live presence, conflict-free concurrent editing, and remote draft streaming remain out of scope.
- Native Dioxus palette and layer drag sources use HTML5 dragstart/dragend; an unsuccessful drop emits CancelDrag. The iframe drop handler sets dropEffect explicitly. Parent pointerup/pointercancel must not cancel a drag that is crossing the iframe boundary.
- Source changes do not count as runtime evidence. Dioxus WASM compilation, mounted iframe/drag/resize tests, PostgreSQL integration execution, and the complete adapter audit remain required before release.
