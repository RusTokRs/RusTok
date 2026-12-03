# Canonical JWT keyring document

- Date: 2026-11-25
- Decision status: Accepted
- Implementation status: In progress
- Owners: Auth; server host composition
- Extends: [Process-local JWT keyring publication](2026-11-25-jwt-hot-rotation.md), [durable JWT generation fence](2026-11-25-jwt-generation-fence.md) and [canonical JWT claims](2026-11-25-jwt-canonical-claims.md).
- Supersedes: None
- Superseded by: None

## Context

The deployment-mounted keyring is a repository-owned format. An unused schema discriminator
would let stale candidate shapes coexist.

## Decision

The secret-manager-mounted keyring document is a repository-owned pre-release
contract. AGENTS.md §13 requires a single canonical shape, so remove the
schema_version field and reject it as an unknown field. All four purpose
entries remain required. Do not add a previous-format reader.

Generation is a monotonic security-state identifier, not a schema version.
The canonical file accepts generations from 1 through i64::MAX, consistent
with the durable PostgreSQL fence. Runtime initialization and publication
also reject values above that maximum, including for unmanaged embedders.
Generation zero remains reserved for static cluster initialization, not a
file or a process-local rotation candidate. Keep identity tombstones,
lease and witness fencing, exact key identities and atomic publication.

## Cutover and verification

Remove the obsolete schema tag from deployment documents before starting
the current binary. Keep the actual monotonic generation and existing
key material; do not reset the durable authority or witness to change a
configuration shape. The earlier persisted metadata cutover remains
subject to its separate retained-state requirements.

Source regressions exercise the canonical shape, rejection of the old
tag, zero and overflow generations, direct runtime constructors and
publication. Update all deployment fixtures to the canonical shape.
No database schema changes or dependencies are introduced. Scoped Auth
and host compilation, tests and ADR verification remain pending.

## Sources of truth and ownership

The configured secret file supplies candidate material. Auth prepares the keyrings and the host
publishes the admitted snapshot.

## Invariants

The document has one strict shape and four purpose rings. Unknown fields, including the retired
schema discriminator, are rejected.

## Non-goals

This decision governs the keyring document shape. It does not establish external JWT
compatibility or database recovery authority.

## Data, transaction, and concurrency boundary

Validate the whole document before admission and publish the prepared generation as a unit.

## Context dimensions

The ring is selected by trusted credential purpose. Tenant authorization remains a separate
claim and application boundary.

## Events and projections

The process snapshot and durable admission metadata are derived from the candidate. No secret
material enters a status projection.

## Failure semantics

A malformed initial candidate fails admission. A reload cannot replace the live keyrings with a
partial candidate.

## Migration and cutover

Install the canonical document and coordinated readers together under the migration rules below.

## Alternatives considered

Multiple document parsers or a version-discriminated compatibility bridge would admit obsolete
repository-owned state.

## Verification

Verify shape rejection, exact canonical round trip, and generation admission. See the source
verification below.

## Consequences

Existing operators must update the mounted document before starting the new readers.
