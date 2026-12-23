# rustok-workflow-admin

## Platform Capability Bindings

The host registers the package from the admin UI manifest. Selection uses the workflow_id query key. The server function accepts typed operations and uses the authenticated GraphQL contract for journal and scenario operations. CSR uses the same operations directly. Mutations need hydration or CSR. The native list uses WorkflowService with HostRuntimeContext, the matching actor and tenant, an enabled module and workflows:list.

## Domain Collaborations

Inspect process definitions, step policies, execution and version history. The journal is owned by Workflow. An operator may look up a pending wait for a selected execution. Managing a run requires `workflows:manage`. A signal addresses the current step and execution, and cancellation requires confirmation. The workspace never edits process definitions.

## Public surface

`WorkflowAdmin` uses the logical route `/modules/workflow`. The embedded host mounts it at `/admin/modules/workflow`. Use ?workflow_id=<uuid> to select a process.

## Minimum Contract Set

### Input DTOs/Commands

Workflow summary, definition, execution, version and pending wait. Signal input retains execution ID, step ID, signal and a JSON payload.

### Domain Invariants

The owner validates current tenant access, operation permission and state. UI selection and module visibility grant no authority.

### Events / Outbox Side Effects

The UI issues commands only. Workflow owns execution receipts and durable effects.

### Errors / Failure Codes

Missing targets, unavailable reads or rejected mutations are shown as failures. A missing confirmation does not authorize automatic replay.
