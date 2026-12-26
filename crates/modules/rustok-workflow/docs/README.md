# `rustok-workflow` Documentation

## Purpose

Provide a durable execution service for platform modules and a single
journal for plans supplied by the optional scenario author.

Workflow fixtures use the platform test host for module grants. Disabling an
author or activity provider targets only the current project, including
withdrawal during cron execution, timer resumption and compensation.

## Responsibility Zone

[Platform processes and tenant automation](../../../../DECISIONS/2026-12-22-workflow-and-automation.md)
separates native processes from user-authored scenarios. The [delivery plan](implementation-plan.md) records verified paths and rollout checks.

| Operation | Responsible owner | Required evidence |
| --- | --- | --- |
| Define and start | Domain module through Workflow | Stable definition identity, version, tenant, correlation and authorized input |
| Execute an activity | Domain owner | Durable receipt or idempotency key for the logical effect |
| Sleep or wait for a signal | Workflow | Pinned plan, cursor, context, due time or expected signal and step ID |
| Resume | Workflow worker or authorized controller | Conditional ownership of the current wait and current tenant authority |
| Cancel | Authorized operator | A completed cancellation cannot be resumed by a late timer or signal |
| Compensate | Domain owner under Workflow sequencing | Explicit inverse of completed work in reverse order |
| Reconcile | Human operator and effect owner | Verified effect outcome and evidence that the previous worker is fenced |

For example, an approval process records the request, waits for a decision
and publishes a signal after approval. Address the decision to the exact
tenant, execution and waiting step. A second approval for an old step cannot
approve a later step. Configure a deadline where a missing decision must
end the run. A workflow signal emitted on the event bus is a separate
mechanism for triggering a new execution.

On upgrade, migrate before starting new workers. Never reconstruct the next
step of an old interrupted execution from an edited definition. Inspect old
unresolved work manually. Check worker health, overdue timers, pending human
decisions and uncertain effects separately. A pending decision does not
require an active process thread. On rollback, drain new work and preserve all
continuation and evidence rows until every affected execution is accounted for.
The down migration refuses to drop active cursors, unresolved runs and
recorded operator reviews. Leave the additive table in place during an
application rollback when those records must be retained. Stop writers
before any schema downgrade.

## Monotonic schedule versions and clock skew

The owner derives the schedule revision from the Workflow definition update
timestamp. Definition writes and step-graph mutations advance it strictly
monotonically, even if two edits land in the same database timestamp tick.
A failure-count increment alone is bookkeeping and no longer invalidates
pending cron occurrences; a real automatic transition to `paused` does.
For a workflow whose last update was recorded ahead of local UTC because
of replica clock skew, the new cursor is capped at the current UTC instant
rather than postponing all cron firings until the future timestamp.

## Active cron admission and deletion safety

Draft Workflow definitions may contain incomplete cron expressions. Activating
a cron, changing an already active cron expression, or restoring an active
definition now validates the expression with the same parser the scheduler
uses (maximum 512 bytes). Invalid active definitions return
`InvalidTriggerConfig` without a partial workflow update.

Workflow deletion now returns `409 workflow_deletion_blocked` while any
running or reconciliation-required execution exists, or when a cron firing is
running or awaiting reconciliation. Unstarted pending firings are cancelled
by explicit workflow deletion. This prevents a parent-row
cascade from erasing unresolved owner receipts before the side effects are
accounted for. Once those states become terminal, the existing hard-delete
behavior and its historical-data retention implications still apply; no
new automatic history purge is introduced here.

## Workflow step deadlines and retry semantics

The engine now enforces optional `timeout_ms` for every attempt of a step.
Valid supplied values are between 1 ms and 1 hour; the absent value leaves
the executor's own limits in effect. Invalid values are rejected on creation,
update and version restore. For a pure step, an exhausted timeout ends in
`timed_out` (or may be skipped/retried by the declared error policy).
On retry success, `stop_with` ends the chain just as it does on the first
attempt. A missing provider is an admission error even when the step requests skip.

A timeout or error from an external step does not prove cancellation of remote
side effects; the step and execution are `reconciliation_required` instead of
`failed`. Even an `InvalidStepConfig` returned by a pluggable external step
cannot prove the failure occurred before a remote send. No automatic retry or
skip occurs for these ambiguous effects.

## Durable cron scheduling and recovery (proposed ADR, 2026-11-23)

Workflow owns `workflow_cron_cursors`, `workflow_cron_firings`, and immutable
`workflow_cron_reconciliation_decisions`. The migration is additive and must
be applied before the host starts the cron scheduler; missing schema fails
bootstrap. The cursor and at most 32 due slots advance in one transaction
under a compare-and-set generation, with unique
`(workflow_id, schedule_revision, scheduled_at)` admission. A bounded active
workflow page is scanned on each tick; the revision changes on workflow edits,
including mutations of its step graph. The first cursor is bounded by a 24-hour
initial catch-up horizon; persistent cursors catch up later downtime over
multiple ticks. A queue row is claimed by one replica with a conditional
pending-to-running write, and its UUID becomes the Workflow execution's stable
`trigger_event_id`.

Completed and failed execution receipts are replayed without executing
steps twice. An existing running or `reconciliation_required` receipt is
*never* interpreted as safe to replay. External HTTP/notification/script
errors enter reconciliation rather than performing blind `OnError::Retry`
or `OnError::Skip`. A validation-looking error from a pluggable external
executor does not prove the effect was never sent. The event listener now awaits its execution instead of
acknowledging after a detached spawn.

The tenant-scoped REST GET `/api/workflows/cron/reconciliation` and GraphQL
`workflowCronReconciliation` require `workflow_executions:list`.
The REST POST `/api/workflows/cron/reconciliation/{firing_id}` and GraphQL
`reconcileWorkflowCronFiring` require `workflows:manage` plus a human actor
and explicit, bounded evidence. `confirm_terminal` requires an existing
terminal execution. `requeue_confirmed_unstarted` is allowed only when no
execution journal exists and the operator explicitly attests that the prior
worker is stopped/fenced. The decision and evidence are committed in the same
transaction as the firing status; a stale attempt cannot commit afterward.

This contract does not make arbitrary external providers exactly-once, and
an attestation is not a technical proof that a still-running remote side
effect was cancelled. Review any old `running` execution before retry; do
not reset it based solely on time. See the plan for test evidence.
Architecture is tracked in [the proposed ADR](../../../../DECISIONS/2026-11-23-workflow-cron-durable-scheduling-and-recovery.md).

## Cron execution task lifecycle (2026-11-23)

The Workflow owner tracks cron-fired execution tasks in its scheduler-owned
`JoinSet`, rather than detaching `tokio::spawn` handles. The host calls
`WorkflowCronScheduler::start_with_stop`: a stop signal prevents admission of
further scheduled executions, including after the workflow/step read awaits,
and the scheduler joins already-started executions before returning. Completed
tasks are reaped and panics observed during subsequent cron ticks. Aborting or
dropping the scheduler's task cancels remaining children instead of leaving
them detached. The existing `start` API still supports callers without a host
stop signal, but it also owns its execution tasks.

The database schedule claims and fencing described above coordinate replicas.
A shutdown alone cannot resolve an external call with a missing response.

## Execution controls

| GraphQL | REST under `/api/workflows/executions/{id}` | Required permission |
| --- | --- | --- |
| `workflowPendingWait(executionId)` | GET `/wait` | `workflow_executions:read` |
| `signalWorkflow(executionId, stepId, signal, payload)` | POST `/signal` | `workflows:manage` |
| `cancelWorkflowExecution(executionId)` | POST `/cancel` | `workflows:manage` |
| `workflowExecutionReview(executionId)` | GET `/review` | `workflow_executions:read` |
| `closeInterruptedWorkflow(executionId, evidence, priorWorkerFenced)` | POST `/review` | Human with `workflows:manage` |

For a non-cron execution in reconciliation, inspect the failed attempt with
the domain owner, stop the previous worker and account for all effects and
any manual compensation. If the review returns `pending`, submit
`{"prior_worker_fenced":true,"evidence":"Ticket OPS-4821 confirms reversal and worker termination"}`.
Use 32 to 2048 UTF-8 bytes of evidence without secrets. The operation closes
the interrupted run as failed. It never repeats work or marks the remaining
steps successful. The original step receipt remains unchanged. The review
then shows the operator ID and closure time. The owner retains evidence
in the cursor until the parent history is deleted. Cron and historical
runs without a cursor cannot be closed through this operation.

Read the wait before sending a decision. A live wait reports `phase`,
`step_id`, `wake_at`, `signal`, `attempt` and `compensating`. For example,
POST the following object to the signal endpoint using the returned step ID.

```json
{"step_id":"418b91ed-5cf3-4826-b97b-7f11783be567","signal":"approved","payload":{"decision":"approve"}}
```

A false result means that no transition was accepted. Refresh the same run.
An accepted signal continues the pinned plan and does not create a new run.
Cancellation is cooperative. In-flight effects and compensation cannot be
cancelled. A cancelled run may finish its explicit inverse steps before
becoming terminal. Waiting runs remain `running` and carry a separate
checkpoint. The unconfirmed list excludes active continuations.

## Integration

The [process API](../ports/README.md) describes registration, typed inputs
and inverse actions. A plan accepts up to 256 operations. Non-cron timers
accept `delay_ms` or `duration_seconds` up to 365 days. Signal waits use
`{"signal":"approved"}` with an optional deadline. A timeout stops a
decision step. A retry of proven safe work uses at most 10 retries and an
exponential delay capped at 300 seconds. A missing provider or unknown
external outcome cannot be skipped. An unconfirmed effect needs investigation.

The worker requires the Workflow migration that adds `workflow_continuations`.
Run the background worker profile with `workflow_cron_enabled` enabled.
It scans overdue tenants in bounded pages, checks tenant enablement and
claims a generation before each transition. There is no open transaction
during a domain call. Timers and decision waits release the worker.
An interrupted external call can remain in flight until the recorded
deadline plus a grace interval. Never infer its result from elapsed time.

The [Automation guide](../../rustok-automation/docs/README.md) owns the
template catalog and webhook entry. Core storage retains executable
definitions, their version history and existing execution identifiers.
Operators inspect native plans alongside scenarios. The reserved `process:`
name prefix is unavailable for new names. A pre-existing scenario with this
prefix keeps its identity and can still be edited or renamed. The trigger
determines ownership. Scenario authors cannot submit a process trigger or
native activity steps.

## Workflow signals

Set `event_type` in an `emit_event` step to a signal name such as
`integration.crm.synced`. A receiving Workflow uses an Event trigger with
`event_type` set to `workflow.signal.integration.crm.synced`. Signal selectors
match exactly in tenants with Workflow enabled. The envelope carries execution
and step identities, the signal name and the bounded Workflow chain. It carries no step configuration or
workflow context. The receiving Workflow can read the signal and source IDs
under `context.event`.

The host supplies the same Events publisher to manual, webhook, cron and
event-driven executions. A chain stops before repeating a Workflow identity
and at a maximum of 16 emitting Workflows. Delivery retries use the source
event ID to find the original execution. A confirmed rollback follows the
step's error policy. An uncertain commit requires reconciliation.

## Verification

- `cargo xtask module validate workflow`
- `cargo xtask module test workflow`
- `node scripts/verify/verify-workflow-admin-boundary.mjs`
- targeted tests for trigger matching, step execution, tenant isolation and transport/UI contracts

## Related Documentation

- [README crate](../README.md)
- [Implementation plan](./implementation-plan.md)
- [CRATE_API](../CRATE_API.md)
- [Event flow contract](../../../../docs/architecture/event-flow-contract.md)
