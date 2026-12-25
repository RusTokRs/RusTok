# forum-16-postgres-runtime-proof

Status: requires_exact_ci_evidence.

- status: requires_exact_ci_evidence
- `topic_read_state_postgres` runs only against an explicitly disposable
  `RUSTOK_FORUM_TEST_DATABASE_URL`, with independent physical template0
  databases and registered one-session connections.
- The concurrent-device case observes both exact PostgreSQL blocker edges
  before release; it verifies the component-wise maximum, both precise
  monotonicity-trigger diagnoses, unchanged state, stale replay and refusal
  above the visible high-water marks.
- The aggregate case seeds 128 topics, 8,192 approved replies and 512
  revisions, with four unread-state partitions in a 100-topic owner projection.
  It uses the strict existing Taxonomy read provider for exact owner admission.
- `EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, FORMAT JSON)` checks bounded rows,
  absence of per-topic SubPlans and all required relations. A separate index
  capability plan is checked; both JSON plans are emitted in the scoped logs.
  No latency threshold or fixed production planner choice is claimed.

The exact execution record is maintained in the shared
[test-utils implementation-plan.md](../../../utils/rustok-test-utils/docs/implementation-plan.md)
under Forum read-state fixture ownership. An ignored or zero-test invocation
does not qualify. FORUM-20 host composition and production admission are
independent of this fixture evidence.
