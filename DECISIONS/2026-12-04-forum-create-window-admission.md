# Forum create-window admission

- Date: 2026-12-04
- Decision status: Accepted
- Implementation status: In progress
- Owners: `rustok-forum`
- Extends: [Owner-local operations](./2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md)
- Supersedes: [Posting-policy window enforcement](./2026-11-27-forum-posting-policy-window-enforcement.md), only its advisory-count admission for Forum-local creates
- Superseded by: None

## Context

The composer observes persisted creates before the write transaction. Two
requests can observe the same remaining allowance before either acquires the
category-tree lock. Serializing inserts does not correct stale observations.

## Decision

Keep the existing preflight capability, actor, tenant, rule-drift and
unavailable-fact contracts. After taking the writer lock and enforcing
authorization and cooldown, refresh a successful create-window fact through
the current transaction before the pure evaluator decides. Reuse the exact
owner-local count query from the read port. No external fact-owner call is
introduced inside the transaction.

## Sources of truth and invariants

Forum topic/reply rows remain authoritative, including soft-deleted and
moderated attempts. Count scope, inclusive time boundaries, action separation,
system/service exemptions and typed denials do not change. Missing facts are
not replaced with local success. A refused create may not insert rows,
allocate reply positions, update projections or publish events.

## Transaction and concurrency

PostgreSQL ordinary creates already take the same tenant category-tree
transaction lock; the refresh follows that lock. SQLite retains existing
database write serialization and conflict behavior. This is not distributed
reservation, admission for direct SQL or exempt imports, or a guarantee for
other writer paths. PostgreSQL and SQLite concurrent-writer runtime proof
remains pending.

## Context and failure behavior

The existing actor, tenant and action validated by the composer are reused.
A transaction observation failure fails closed as an internal posting-policy
error, never a zero count. Rate-limit and retry-after semantics are retained.
No new transport contract, event, index, schema migration or projection.

## Alternatives and non-goals

A separate reservation table or distributed limiter is unnecessary for this
owner-local correction. Redesign of the host composer, edit/bump policy,
administrative settings UI and global quotas are separate work.

## Verification

Source regression `posting_policy_create_windows_reject_stale_preflight_observations`
uses valid but stale zero-count facts with a one-create limit and disabled
cooldowns, checks both owners and compares every persisted table after denial.
Existing real-fact, expiry, actor and missing-dependency regressions remain
applicable. No tests or compilation were run. Maintainer verification:
`cargo test -p rustok-forum --test posting_limits_sqlite`, followed by a
PostgreSQL competing-create scenario using two connections and the same author.
