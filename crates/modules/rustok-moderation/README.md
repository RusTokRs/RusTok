# rustok-moderation

`rustok-moderation` is the cross-domain owner for moderation reports, cases,
decisions, application orchestration, appeals, receipts, and auditable enforcement.

## Ownership

The module owns:

- user, domain, automated, and system reports;
- moderation cases and report deduplication;
- queue assignment and case revision;
- immutable moderation decisions, policy snapshots, and typed effect persistence;
- durable decision-application intent, retry, and applied evidence;
- idempotency receipts;
- moderation events, appeals, and cross-domain audit history.

The module does not own forum topics, blog posts, comments, groups, group memberships,
reviews, products, marketplace listings, seller profiles, messages, media assets, user
profiles, or the current enforcement state stored by those owners.

A domain owner keeps authority over its own object and applies a validated decision through
`ModerationSubjectCommandPort`. The moderation owner never updates another module's tables
and never treats a decided case as an applied domain mutation.

### Schema composition

The four owner migrations are independent of Checkout tables. The canonical
migration source supports an explicit historical Checkout-order projection
for a combined plan that already selects Checkout; a Content-only build uses
the independent chain without changing any DDL or published migration name.


## Neutral contract

`rustok-moderation-ports` owns the cross-domain contract so domain modules do not depend on the
moderation persistence owner. It contains:

- subject and scope identity;
- reason and decision kinds;
- typed/versioned decision effects, including expiry and bounded canonical capability sets;
- `ApplyModerationDecisionCommand` and `ModerationDecisionApplication`;
- `ModerationSubjectCommandPort`;
- existing report/case command, read and operator recovery contracts.

The [portable package](ports/README.md) contains no SeaORM entities, migrations, owner
services, queues, or transports. Trusted native hosts use the separate
[embedded package](embedded/README.md) for factories and selected registration.
The owner facade serves the same contract identities; domain adapters depend directly
on the defining portable and native packages, never owner runtime.

Duplicate `(subject_module, subject_kind)` registrations and factory/adapter key mismatches
fail startup. Missing adapters remain unavailable/retryable and never imply successful
application.

## Decision effects

New decisions require a v1 `ModerationDecisionEffect` compatible with their decision kind.
The effect enters command identity and immutable decision hashing, and is persisted in
`moderation_decision_effects` in the same owner transaction as the decision.

Supported effect families include no mutation, visibility change, lock, interaction
restriction, edit/publication requirements, subject suspension with optional expiry,
escalation, and account-sanction recommendation. Capability sets are bounded, unique, and
canonically ordered.

Historical decisions created before effect persistence remain readable with `effect: None`.
They are not eligible for subject-adapter dispatch until explicit re-review or a truthful
migration; no permanent sanction is inferred.

## Boundary

```text
forum/blog/comments/groups/reviews/marketplace/media/messages
                              |
                 report / subject reference
                              v
                    rustok-moderation
               reports -> cases -> decisions
                              |
               durable application operation
                              v
             rustok-moderation-embedded registry
                              |
                              v
                    authoritative owner
```

Cross-domain references are immutable logical references:

- `subject_module`;
- `subject_kind`;
- `subject_id`;
- `subject_revision`;
- typed scope kind and optional scope ID.

There are no foreign keys from moderation tables to domain-owned tables.

## Groups compatibility

Groups is the reference membership-scoped integration:

- moderation owns case, decision, application, retry, and appeal workflow;
- Groups owns membership/access enforcement, expiry evaluation, membership revision,
  domain receipts, and domain audit;
- membership decisions use subject kind `group_membership`, membership UUID, and a
  monotonic membership revision;
- group-local scope carries the group UUID;
- Groups stores bounded decision provenance, not copied case notes or policy snapshots;
- moderation admin owns queues/cases; Groups UI may expose current local enforcement state
  and authorized direct domain actions.

## Current source slice

The current source provides:

- report/case/decision owner services and FBA read/command ports;
- neutral subject/scope/effect/application contracts and explicit adapter/factory registries;
- typed decision-effect validation, hash binding, persistence, and truthful legacy reads;
- durable decision-application operations with bounded exact adapter dispatch through the
  shared `ModuleWorkScheduler`;
- host materialization/composition for the accepted Forum producer integration;
- moderation-specific `moderation_cases` RBAC plus authorized recovery and fresh-revision
  re-review GraphQL transport;
- idempotent operator recovery and truthful legacy-terminal reconciliation;
- PostgreSQL/SQLite migration, application, dispatcher, lost-response, scheduler,
  host-composition and Forum revision/effect/concurrency evidence retained in the repository;
- source boundary guards under `scripts/verify/`.

The bounded FORUM-19 producer integration is complete. Forum user reports on topics and replies enter
through the Forum-owned `ForumModerationReportPort`, which the host composes onto `submit_report`; see
`DECISIONS/2026-10-09-forum-user-reports-via-moderation.md`. Remaining source/product work includes
transactional/public Moderation application event contracts, the Groups membership-scoped
expiry reference adapter and later accepted producer adapters, broader module-owned admin UI,
versioned policies, appeals, automated providers and capability-scoped sanctions. Unsupported
Forum effects remain fail-closed until exact owner semantics are accepted. Deployment-dependent
promotion and release evidence belong to the final production-validation phase rather than
keeping completed implementation slices open. See `docs/implementation-plan.md` for canonical
order and evidence gates.

## Known Limitations / Pending Implementation

Public application events, unsupported owner effects and independent/deployed
transport acceptance remain open. The portable/native split does not introduce
a remote provider or advance those product gates. See the live implementation
plan for verified scope.

## Docs

- [Public Contract Reference (CRATE_API.md)](./CRATE_API.md)
- [Module docs](./docs/README.md)
- [Platform docs index](../../../docs/index.md)

