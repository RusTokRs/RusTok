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

## Sources of truth and ownership

Forum owns the create-window count. Persisted topics and replies remain
authoritative, including soft-deleted and moderated attempts. The preflight
fact is an observation of those rows.

## Invariants

### Allowed states

The existing inclusive time boundary, per-action count, and system/service
exemptions apply. A successful refresh supplies the admission evaluator with
an observation taken inside the write transaction.

### Forbidden states

A missing fact cannot satisfy a required rule. A refused create cannot insert
rows, allocate reply positions, update projections or publish events.

## Non-goals

The decision covers ordinary Forum-local creates. Direct SQL, exempt imports
and other writers remain outside that contract. The host composer, edit and
bump policy, administrative settings UI and global quotas are separate work.

## Data, transaction, and concurrency boundary

PostgreSQL ordinary creates already take the same tenant category-tree
transaction lock. The refresh follows that lock. SQLite retains existing
database write serialization and conflict behavior.

## Context dimensions

The refresh reuses the tenant, actor and action already validated by the
composer. It evaluates the configured duration against the current UTC time.

## Events and projections

Successful creates retain their existing event and projection contracts.
Admission reads Forum rows directly.

## Failure semantics

A transaction observation failure returns an internal posting-policy error.
Rate-limit denials retain their typed error and retry-after information.

## Migration and cutover

The cutover replaces the advisory count in ordinary Forum-local create
transactions. It requires no schema migration or transport change.

## Alternatives considered

Continuing to use the preflight count permits concurrent requests to consume
the same allowance. A reservation table or distributed limiter would add
state for a decision that the existing transaction lock can serialize.

## Verification

Source regression `posting_policy_create_windows_reject_stale_preflight_observations`
uses valid but stale zero-count facts with a one-create limit and disabled
cooldowns, checks both owners and compares every persisted table after denial.
Existing real-fact, expiry, actor and missing-dependency regressions remain
applicable. No tests or compilation were run. Maintainer verification:
`cargo test -p rustok-forum --test posting_limits_sqlite`, followed by a
PostgreSQL competing-create scenario using two connections and the same author.

## Consequences

Each create with a resolved window reads the count again under the existing
transaction lock. Concurrent-writer runtime proof remains pending for SQLite
and PostgreSQL.
