# rustok-automation-admin

## Platform Capability Bindings

The host registers the package from the admin UI manifest. Selection uses the workflow_id query key. The server function accepts typed operations and uses the authenticated GraphQL contract for journal and scenario operations. CSR uses the same operations directly. Mutations need hydration or CSR. Both Automation and Workflow must be enabled. The template list uses workflowTemplates and creation uses createWorkflowFromTemplate. No private Workflow runtime is linked.

## Domain Collaborations

Create tenant scenarios from scratch or from templates, edit triggers and webhook settings, append or remove ordered steps, restore versions, activate or pause a scenario and run manual scenarios. Code-owned processes are excluded using the summary discriminator and rejected again on detail entry. Workflow owns executable state and the journal.

## Public surface

`AutomationAdmin` uses the logical route `/modules/automation`. The embedded host mounts it at `/admin/modules/automation`. The editor opens with ?workflow_id=<uuid>, a new scenario with ?mode=new and the gallery at /modules/automation/templates.

## Minimum Contract Set

### Input DTOs/Commands

Scenario summary and editor, trigger configuration, ordered step input, template identifier, version number and manual run payload.

### Domain Invariants

The owner validates current tenant access, operation permission and state. UI selection and module visibility grant no authority.

### Events / Outbox Side Effects

The UI issues commands only. Workflow owns execution receipts and durable effects.

### Errors / Failure Codes

Missing targets, unavailable reads or rejected mutations are shown as failures. A missing confirmation does not authorize automatic replay.
