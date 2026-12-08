# Query Graph execution inside rustok-index

- Date: 2026-12-03
- Decision status: Accepted
- Implementation status: In progress
- Owners: Index, Distribution, participating read contract owners
- Extends: [Index Engine](./2026-07-23-index-engine-rewrite.md), [Distribution owner reads](./2026-11-08-distribution-index-owner-read-contracts.md)
- Supersedes: None
- Superseded by: None

## Context

The same storefront list can run with embedded Product and Channel or independently
deployed owners. A title displayed on an already selected card can come from a batch
read. A price that determines the first twenty cards must participate before paging.
Replicating every linked entity adds refresh, deletion and recovery work even for
display-only fields. Calling each owner after paging can lose matches and corrupt totals.

Today the Index planner targets materialized PostgreSQL records. Product serves the
catalog through its typed port. This decision extends the set of execution strategies
inside the existing core module. The [delivery plan](../crates/modules/rustok-index/docs/implementation-plan.md#query-graph-delivery)
records the current paths, first consumer and evidence required for adoption.

## Decision

Keep one module identity, `index`. **Query Graph** means planning a structured read
over explicitly published entities, fields and links. The caller uses its existing
typed operation. An adapter describes the required result, allowed relations, scope,
consistency and budget. Index validates that request and chooses an admitted plan.
One operation can use a single owner without registering any materialized source.

Use the existing schema, path, filter and ordering vocabulary. Separate the logical
description from physical capabilities such as SQL admission or replay. Derive the
materialized mapping from the same owner declaration. A link alone grants neither
read permission nor an obligation to copy data.

| Strategy | Admission and execution |
| --- | --- |
| Direct | One published owner operation supplies the required result. It may run locally or over its transport. Prefer this for ordinary reads. |
| SQL join | All participating owners publish compatible, parameterized read projections, including visibility, on one database and snapshot. Distribution binds those contracts. Index sees typed inputs and results. |
| Federated | One admitted root operation selects the page. Fetch display fields through bounded, deduplicated batches. A remote selection predicate requires a complete bounded set with compatible revision evidence before paging. Reject plans that need unbounded scans or per-row calls. |
| Materialized | Execute through the existing Index query port when selected sources cover the request, persisted schemas are ready and freshness meets the operation contract. Useful for global filtering, ordering and exact counts across independent stores. |

Choose the root strategy first. It may include bounded display enrichment. Filter
candidate plans by correctness, authorization, topology and resource bounds. Use
deterministic preference per operation and deployment backed by measurements. Start
with the owner as default. A more expensive strategy needs a named query and evidence.
Expose the choice and rejection reasons to operators. Keep selection internal.

## Sources of truth and ownership

- Domain owners define identity, cardinality, relation membership, visibility,
  derived value semantics, typed results and allowed read capabilities. Owners can
  run independently with their own ports. Keep the original owner binding available
  to adapters to prevent recursion.
- Index owns generic validation, planning, execution limits and its existing
  [materialized storage](./2026-07-24-index-storage-layout.md). Its core has no
  source-domain imports or knowledge of private tables.
- Distribution selects bridges through published owner contracts. The host composes
  one immutable generation of runtime extensions and supplies trusted request context.
  Reuse registered descriptors. Reject conflicting definitions and dangling links.
- Search owns ranking, documents, facets for ranked results and audience enforcement
  under the [projection](./2026-10-25-search-projection-driver-ownership.md) and
  [audience](./2026-10-25-search-audience-declared-corpus.md) decisions.

## Invariants

1. Define the result identity first. Product lists count products once. Offer lists
   count eligible listings. Apply membership, visibility and filters before totals,
   facets, ordering and page boundaries. Stable ties end in root identity. Post-page
   enrichment cannot change membership, order, totals or access.
2. Independent existential predicates retain their existing meaning. A scoped
   existential predicate binds its nested conditions to **one** child identity.
   For red/41 and blue/42, “has red” and “has 42” are both true. “Has a red 42”
   is false. Nested scopes must retain the same variant and eligible offer when
   computing a matching minimum price. Define whether projections include all
   children or only matches. Follow [variant axes](./2026-09-18-unified-variant-axis-architecture.md).
3. Every field used for selection, sorting, aggregation, traversal or output must
   be admitted for that purpose. Apply linked visibility inside predicates and
   aggregates. A hidden row cannot affect counts, ordering or existence tests.
4. Bound depth, fan-out, projected children, operands, bytes, calls and elapsed time.
   Reject ambiguous paths, unsupported operations and exhausted budgets explicitly.
   Never truncate a candidate set and return it as complete.

## Non-goals

Keep commands, checkout prices, reservations, posting, privacy and permission decisions
with their owners. Keep REST, GraphQL, native functions and gRPC as transports. The
decision adds no public arbitrary query endpoint, new module slug or universal data mirror.

## Data, transaction, and concurrency boundary

Planning needs no new persistent tables. Specify each operation's consistency before
selection. Where exact snapshot semantics are promised, read membership, order and
count in one read snapshot or prove equivalent owner revisions. Independent RPCs
alone cannot establish that guarantee. A bounded-staleness operation declares its
limit and how each source proves it. Reject missing or mixed evidence.

Bind continuation identity to the normalized request, order, visibility scope,
schema and execution generation where they affect results. Reauthorize every page.
Reuse compatible owner and Index tokens within their scope. Require a restart when
the plan can no longer honor a continuation. Preserve published offset semantics.

## Context dimensions

Propagate trusted tenant, active modules, channel, principal and policy, requested
and fallback locales, market, currency, price context and effective time where relevant.
Use owner timezone and decimal rules. Carry trace context and the remaining deadline
through every hop. Partition any cached result by all result-affecting dimensions
and revisions. Never infer permission from deployment, registration or cached data.

## Events and projections

Direct, joined and batch reads need no projection events. For materialized fields,
retain owner-transactional revision changes and durable delivery, idempotent application,
tombstones, bounded replay and reconciliation. Include changes to linked targets,
visibility, axes and time-dependent eligibility. Check current authority for revocations.
If freshness checks only exclude outdated rows, they cannot prove completeness for
newly matching rows. Require coverage evidence for exact results.

## Failure semantics

Distinguish invalid input, denial, unsupported shape, unavailable owner, stale
projection, invalid continuation and deadline exhaustion. A legitimate empty set
is a successful result. A denial is final. Before execution, a different proven
plan may serve the complete request under the same contract. After failure, propagate
the typed error. Never mix partial pages, silently relax scope or reconstruct an
embedded provider when the selected remote provider fails.

## Migration and cutover

The first supported operation is the filtered Product list. The server binds one
typed list capability for both native and GraphQL storefronts. The Direct plan
captures the selected Product read port, preserves the typed contract and needs no
materialized source. No other strategy is admitted for this operation. Product
facets and other reads keep their existing owner paths. Move the serving operation
to Query Graph once, with Direct delegating to the selected Product owner. Do not first cut over to a
separate materialized storefront. For any serving request, execute exactly one root
plan. Do not mirror live traffic, run a second root read for telemetry, race plans,
or retry a failed plan with a different root. Bounded enrichment within the selected
plan is not a second root read.

Compare candidate and owner reads only in isolated test runs, never on mounted
serving traffic. Admit a non-Direct plan for a specific shape and deployment only
after parity, cost and recovery evidence. It replaces Direct for that scope; it does
not run alongside it. Withdraw admission to restore Direct on subsequent compatible
requests. Reject unsupported requests and incompatible cursors. Preserve existing
data, replay checkpoints and published contracts. This is a serving boundary, not
a direction to stop existing projection maintenance for other consumers. Any
destructive storage change needs its own review.

## Alternatives considered

Universal materialization imposes continuous synchronization on simple reads.
Unrestricted cross-table joins couple deployments to private schemas. A second
Query module would duplicate path resolution and registration. A general distributed
cost optimizer adds complexity before we have comparable workloads. Explicit
operation capabilities let us introduce each strategy where its benefit is measurable.

## Verification

Compare full results, failures and pagination against owner fixtures for every admitted
topology. Exercise concurrent changes, revocation, unavailable dependencies, stale and
replayed data, restart and withdrawal. Measure tail latency, query and RPC counts,
projection write cost and lag. Record exclusions alongside passing cases.

## Consequences

Simple reads avoid replication. Distributed catalogs can retain indexed selection.
Each additional strategy increases the equivalence tests and operational evidence
that the owning team must maintain. Keep a single strategy when it meets the contract
and measured budget.
