# Platform processes and tenant automation

- Date: 2026-12-22
- Decision status: Accepted
- Implementation status: In progress
- Owners: Workflow and Automation
- Extends: [Contract-first Fluid Architecture](./2026-12-13-contract-first-fluid-architecture.md), [Durable side-effect recovery](./2026-11-12-durable-side-effect-recovery.md)
- Supersedes: None
- Superseded by: None

## Context

The former Workflow package combines a visual scenario builder, webhook entry,
integrations and process execution. A module needs to run a platform process even
in a distribution without a visual builder. A tenant needs to disable user
automation without losing evidence of actions already dispatched.

## Decision

Keep two optional native modules. Automation requires Workflow. Workflow can run
alone. A distribution can promote Workflow to a required capability when a
required consumer exists. The host composes providers and supervises workers.

Workflow owns typed process admission, versioned executable plans, ordered steps,
durable time and signal waits, retries, compensation, cancellation, schedule
claims, execution inspection and reconciliation. Domain owners keep business
invariants and implement activities. Completion of a workflow never substitutes
for a domain receipt.

Automation owns tenant-authored scenarios, templates, the builder, webhook
ingress and integration steps. It submits executable plans through the published
Workflow contract. It can extend the available steps only when installed,
bound and enabled. Its initial scope is linear scenarios. A graph editor,
connector marketplace and general scripting environment are outside this cut.

## Sources of truth and ownership

Workflow stores a compiled scenario as a process definition in the existing
workflow tables. Automation owns the authoring semantics. It has no copy of
the execution log and cannot read private Workflow tables. A code-owned
process has a stable identity and revision. An operator can inspect its
executions without acquiring authority to replace the process. Runtime state
is independent of the current editor draft. Admin views are projections.

## Invariants

### Allowed states

A run advances from admission through runnable steps, persistent timer or
signal suspension and resumption to completion, failure, timeout or cancellation.
An ambiguous external attempt enters reconciliation. Compensation is explicit,
in reverse order of confirmed work. The same execution identity survives restart.

### Forbidden states

An unavailable action cannot report success. No automatic repeat of an
unconfirmed external effect, cross-tenant signal, implicit escalation from a
scenario to a native activity, or deletion of unresolved receipts is allowed.

## Non-goals

Workflow does not take over domain state machines, payment policy or AI agent runs. Automation does not introduce another journal or unrestricted access to native activities.

## Data, transaction, and concurrency boundary

Deduplicate event admission by definition and event identity. Reserve scheduled
occurrences under the schedule revision. Persist the selected plan, cursor and
context before giving up a worker. Claim a continuation with a conditional
database write. A competing cancellation, duplicate signal or expired worker
cannot overwrite the winner. Commit transactional signals with their step
receipts. Use a stable effect key or operator reconciliation across external
boundaries. Keep attempt counts and deadlines across restarts.

## Context dimensions

Tenant, authenticated principal and current capabilities constrain admission
and control. Check tenant enablement at dispatch. Preserve event causation and
actor where present. Scheduling uses UTC. Channel, locale and currency are
explicit process inputs when required by the domain. They grant no authority.

## Events and projections

Workflow publishes workflow signals through the transactional event writer.
An event that starts a process and a signal addressed to a waiting execution
have distinct semantics. Inspection reads the owner journal. No cache, search
index or broker offset authorizes progress.

## Failure semantics

Reject invalid plans before dispatch. Retry only safe failures under a bounded
policy. Persist due times so waiting consumes no worker. Surface missing
bindings, malformed input and ambiguous effects separately. Recovery never
infers completion from a missing worker. Operator decisions require evidence.
For a non-cron execution with a pinned plan, a human manager can close the
interrupted run as failed after fencing the worker and accounting for its
effects with the owner. Record evidence and the actor atomically with closure.
Keep the original step receipt. Closure never replays or skips a step to
declare success. Cron decisions remain scoped to their firing attempt.

## Migration and cutover

Preserve definition IDs, foreign keys, permissions, schedule receipts and
execution history. Add durable continuation storage through Workflow migrations.
Existing receipts without a pinned plan require inspection when unresolved.
Install Automation explicitly for tenants using the builder and connectors.
Retain the Workflow execution APIs. Verify both module selections before
enabling traffic. Drain workers before schema rollback and retain unresolved
receipts. Do not dual-write or reconstruct old runs from mutable definitions.

## Alternatives considered

Copying the executor into Automation creates two recovery policies and duplicate
effect hazards. Making Automation mandatory couples every platform operation
to user-facing integration features. Splitting the journal by trigger would
make deduplication and operator inspection dependent on transport.

## Verification

Exercise an engine-only build and a composed build, tenant withdrawal, template
admission, duplicate delivery, restart during a delay, signal races, cancellation,
timeout, compensation and uncertain external effects. Check both admin clients,
migration selection, manifests and owner contracts independently.

## Consequences

The deployed module set determines which integrations can be used. Owners must
retain compatible activity revisions for pending runs. The deployment must
operate recovery workers and monitor unresolved receipts. Evidence and remaining
work live in the [Workflow plan](../crates/modules/rustok-workflow/docs/implementation-plan.md).
