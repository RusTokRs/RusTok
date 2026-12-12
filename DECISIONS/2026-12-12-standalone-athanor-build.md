# Dedicated Athanor build

- Date: 2026-12-12
- Decision status: Accepted
- Implementation status: Implemented
- Owners: Platform distribution and AI
- Extends: [Module presets](./2026-12-08-module-presets.md)
- Supersedes: [Athanor-owned RAG data plane](./2026-07-18-rag-postgres-capability-profiles.md)
- Superseded by: None

## Context

Athanor is a separate project analysis tool. An optional dependency in a
member of the ordinary Cargo workspace still enters its lock and source
resolution. That made unrelated builds depend on availability of Athanor.

## Decision

Build the operator tool in its own Cargo workspace with its own lock and
pinned upstream libraries. Select it by its dedicated manifest only. The
operator can inspect an indexed project's interactive graph locally. No
ordinary preset, tenant toggle, AI feature or host route selects Athanor.

## Sources of truth and ownership

Athanor owns project snapshots, relationships, indexes and HTML projection.
RusToK provides the dedicated operator entry point. AI owns neutral retrieval,
ingestion and citation contracts. The optional adapter in the dedicated build
can consume those contracts. The dependency goes in one direction.

## Invariants

### Allowed states

Core, AI and every normal host resolve without the Athanor source. The
isolated tool can render a graph without a model, AI credentials or a server.

### Forbidden states

No Athanor package in the platform lock, normal builds or tenant catalog.
No automatic indexing, inference, public report hosting or cross-project
lookup. Vector retrieval stays unavailable without a concrete provider.

## Non-goals

No platform graph database, new tenant identity, automatic provider fallback
or publication of a developer's local files to remote users.

## Data, transaction, and concurrency boundary

Read the selected snapshot through Athanor. Each report uses a new private
output directory. Never replace an operator's directory. No platform database
migration, transaction or dual write is involved.

## Context dimensions

The local operator must have access to the entire trusted project. Filesystem
access controls apply. Optional AI ingestion and retrieval retain their own
tenant and source checks. No browser-supplied directory or tenant is accepted.

## Events and projections

Reports reflect a snapshot and are disposable. Regenerate after indexing.
No RusToK worker, outbox event or shared Search index is involved.

## Failure semantics

A missing snapshot or failed projection fails the command. Missing required
retrieval fails the AI task without substituting a different data source.

## Migration and cutover

Move upstream pins and resolution to the dedicated workspace. Preserve the
adapter's source identity and existing project data. No tenant rows exist
for the former support crate. Rebuild with the appropriate lock.

## Alternatives considered

A root feature leaves Cargo resolution coupled. A tenant module would put a
private development tool in unrelated deployments and require a new lifecycle.

## Verification

Check the root workspace, lock, manifests and client dependencies. Build
the isolated executable with its own lock and render a synthetic snapshot.
Verify missing input and refusal to overwrite existing output.

## Consequences

The standalone release has its own dependency review. Ordinary deployments
no longer need the upstream checkout. Reports belong to the operator.
