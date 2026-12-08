# Implementation plan for `rustok-workflow`

## Workflow signal delivery verification

On 2026-12-08, the `emit_event` path passed on PostgreSQL 16.13 through
Outbox and both bundled and external Apache Iggy 0.10.0. The local fixture
used the Workflow service and registered listener with the regular delivery
components. Each profile committed the emitting step, ran the exact signal
trigger once, and stopped the signal chain before returning to the originating
Workflow. Re-delivery to a restarted listener reused the completed execution.

Both Iggy runs used the candidate schema without `sys_events`. The initial
signal committed with the WAL publisher stopped. After the publisher restarted,
the Iggy consumer acknowledged both signals. A fresh consumer group replayed
the same broker messages, and the execution journal retained the original
execution IDs. Production installer admission is tracked in the
[Events implementation plan](../../../libs/rustok-events/docs/implementation-plan.md#before-the-first-stable-release).

## Monotonic cron revision follow-up (source only)

Definition timestamps advance strictly across quick edits or backward
wall clocks; failure-count-only bookkeeping is not a definition change.
A real auto-pause still invalidates previously queued old-version firings.
A future-skewed update timestamp cannot seed a cursor beyond the current
clock and freeze the schedule. Unit source regressions were added; the
canonical SQLite/PostgreSQL checks were not executed.

## Active cron admission / deletion guards (source-only)

Activating or editing an active cron definition now parses a bounded
expression at the Workflow owner write boundary. Invalid active cron edits
and version restores fail within the owning transaction. Hard deletion is
blocked while any execution remains `running` or
`reconciliation_required`, or a cron firing is `running` or
`reconciliation_required`; this preserves evidence needed for recovery.
Unstarted pending firings are cancelled as part of an explicit deletion.
Source regressions cover invalid activation/edit and non-destructive
rejection of admitted/uncertain journals. All verification remains maintainer-owned.

## Step-runner correctness follow-up (source-only, unverified)

The execution journal distinguishes confirmed step failure from
`reconciliation_required` effects. A user-configured step timeout is now
bounded (1..=3,600,000 ms) and enforced per attempt; timeout failures of pure
steps produce terminal `timed_out`, while external step timeouts are
reconciliation-required. Retry success honors `stop_with` and unknown
skipped step types are recorded as `skipped`. A stale heartbeat scan cannot
quarantine a claim that has since refreshed; the terminal firing status is
derived from the durable execution journal even after an in-memory error.
Focused source tests were added but have not been run.

## 2026-11-23 — durable cron admission and uncertainty handling (unverified)

Implemented in source: additive cursor/firing/reconciliation schema, bounded
catch-up and compare-and-set cursor advancement, per-firing claim token,
stable UUID trigger identity and engine's terminal-record idempotency guard.
Aged claims are quarantined rather than replayed. An operator may confirm a
terminal execution, or requeue an unstarted firing only with explicit fenced
worker attestation and transactionally stored human evidence. REST/GraphQL
share permissioned owner commands. Workflow step edits now advance schedule
revisions within their transaction; provider-effect errors never run generic
blind retry/skip. Event listener acknowledgement follows the synchronous
engine result rather than fire-and-forget `spawn`.

Before production integration: approve the proposed ADR, apply and review
migrations for SQLite/PostgreSQL/MySQL, run scoped crate/server checks, exercise
two independent database connections in parallel, process-crash windows,
migration rollback and REST/GraphQL authorization. The first 24 hours of
catch-up are an explicit cutover horizon for workflows lacking a cursor.
Older, already-persisted cursors continue catching up across subsequent ticks.
Long-lived preexisting event executions and external provider uncertainty
remain review-only: never erase their current receipts or auto-replay a
possible side effect. No commands or checks have been run by the agent.

## Current state

`rustok-workflow` owns workflow definitions, execution journal, triggers, step
execution, GraphQL/REST/webhook ingress, and the workflow admin package. It is
not a generic scripting or event-transport layer. Webhook ingress is an
owner-owned Axum surface; cron and event-listener execution remain distinct.

The admin package has reached Phase B: a framework-agnostic core, selected
native/GraphQL transport facade, and explicit Leptos UI adapter. Native server
functions and HTTP/webhook handlers use `HostRuntimeContext` and narrow
`WorkflowHttpRuntime`, without host-framework dependencies.

The owner-owned overview and template gallery are mounted at `/modules/workflow`.
The legacy `/workflows` root redirects there; only workflow detail editing,
execution history, and version history remain host-composed until their atomic
transfer to this package.

## FFA/FBA boundary

- FFA status: `phase_b_ready`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`
- The compatible provider-registry baseline is validated through
  `crates/libs/rustok-fba/contracts/provider-registry-v1.schema.json` before
  Workflow-specific semantic checks run.
- FBA provider contract: `WorkflowReadPort` / `workflow.read_projection.v1` in
  `crates/modules/rustok-workflow/contracts/workflow-fba-registry.json`.
- Static, runtime-order, and compile-free evidence:
  `crates/modules/rustok-workflow/contracts/evidence/workflow-contract-test-static-matrix.json`,
  `crates/modules/rustok-workflow/contracts/evidence/workflow-provider-runtime-order-smoke.json`,
  and `crates/modules/rustok-workflow/contracts/evidence/workflow-read-projection-runtime-smoke.json`.
- `scripts/verify/verify-workflow-admin-boundary.mjs` and
  `npm run verify:workflow:fba` lock the FFA boundary and FBA provider order.

## Open results

1. **Collect live workflow read-parity evidence.** Execute native
   `list_workflows`, GraphQL selected-path reads, tenant scope, and typed
   `PortError` mapping in a composed backend before FBA promotion.
   **Depends on:** a runtime-composed backend and workflow fixtures.
   **Done when:** native and GraphQL paths provide reproducible parity evidence
   for the published read-projection profiles.

2. **Finish production execution-history hardening.** Validate tenant isolation,
   history queries, and failure/retry behavior for the wider execution surface.
   The [signal delivery verification](#workflow-signal-delivery-verification)
   covers PostgreSQL journal persistence and broker replay for `emit_event`.
   **Depends on:** PostgreSQL test environment and trigger runtime fixtures.
   **Done when:** those remaining cases are validated against the production
   persistence path.

3. **Evolve steps and observability only through workflow ownership.** Complete
   `alloy_script` and `notify` capabilities, add `workflow.execution.*`
   telemetry, and consider DAG/branching only for demonstrated product pressure.
   **Depends on:** capability contracts, event schema, and product requirements.
   **Done when:** every new step has execution, failure, observability, and
   documentation semantics without turning workflow into a generic script host.

## Durable waits and resumable executions

- [ ] Verify the existing cron cursor, claim and reconciliation paths on
  PostgreSQL across restart and replica contention. Use the
  [cron proposal](../../../../DECISIONS/2026-11-23-workflow-cron-durable-scheduling-and-recovery.md)
  for its existing scope.
- [ ] Prepare an owner ADR for continuing an existing execution after a durable
  timer expires. Use a delayed reminder for pending editorial review as the
  first scenario and keep publication in the content owner's command. Resolve
  the pinned workflow revision, step identity, pause/cancel
  races, migration of existing definitions, and recovery of ambiguous external
  effects under the [durable side-effect recovery ADR](../../../../DECISIONS/2026-11-12-durable-side-effect-recovery.md).
  After approval, verify that stopping the process during the wait and starting
  two replicas continues from the saved step once without rerunning completed
  effects or keeping a worker occupied during the wait.
- [ ] Add signal-based resumption after timer resumption passes. Start with one
  authenticated approval or provider callback. Verify that duplicate, expired,
  cancelled and wrong-tenant signals cannot advance the run, and that the
  operator can see a waiting or reconciliation-required run through the
  supported admin surfaces. Keep parallel steps and a general DAG behind a
  workflow that requires them.

## Verification

- `npm run verify:workflow:admin-boundary`
- `npm run verify:workflow:fba`
- `cargo xtask module validate workflow`
- `cargo xtask module test workflow`
- Targeted trigger, step, execution-journal, tenant-isolation, and admin/runtime
  contract tests.

## Change rules

1. Keep workflow orchestration, ingress, and execution history in this module.
2. Update local docs, `rustok-module.toml`, and event/capability documentation
   with a workflow contract change.
3. Update this status block and `docs/modules/registry.md` with an FFA/FBA
   boundary change.
