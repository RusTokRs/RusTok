# @rustok/workflow-admin

## Platform Capability Bindings

The host composes the package through the module registry. Dashboard requests carry the expected session ID and tenant scope to the shared GraphQL gateway.

## Domain Collaborations

Inspect process definitions, step policies, execution and version history. The journal is owned by Workflow. An operator may look up a pending wait for a selected execution. Managing a run requires `workflows:manage`. A signal addresses the current step and execution, and cancellation requires confirmation. The workspace never edits process definitions.

## Public surface

`WorkflowsPage and WorkflowDetailPage` at `/dashboard/workflows`. Use /dashboard/workflows/<workflowId> to select a process.

## Minimum Contract Set

### Input DTOs/Commands

Workflow summary, definition, execution, version and pending wait. Signal input retains execution ID, step ID, signal and a JSON payload.

### Domain Invariants

The owner validates current tenant access, operation permission and state. UI selection and module visibility grant no authority.

### Events / Outbox Side Effects

The UI issues commands only. Workflow owns execution receipts and durable effects.

### Errors / Failure Codes

Missing targets, unavailable reads or rejected mutations are shown as failures. A missing confirmation does not authorize automatic replay.
