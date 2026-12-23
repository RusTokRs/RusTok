# @rustok/automation-admin

## Platform Capability Bindings

The host composes the package through the module registry. Dashboard requests carry the expected session ID and tenant scope to the shared GraphQL gateway. Both Automation and Workflow must be enabled. The template list uses workflowTemplates and creation uses createWorkflowFromTemplate. No private Workflow runtime is linked.

## Domain Collaborations

Create tenant scenarios from scratch or from templates, edit triggers and webhook settings, append or remove ordered steps, restore versions, activate or pause a scenario and run manual scenarios. Code-owned processes are excluded using the summary discriminator and rejected again on detail entry. Workflow owns executable state and the journal.

## Public surface

`AutomationPage and WorkflowFormPage` at `/dashboard/automation`. Use /dashboard/automation/new or /dashboard/automation/<workflowId>. The gallery is on the overview.

## Minimum Contract Set

### Input DTOs/Commands

Scenario summary and editor, trigger configuration, ordered step input, template identifier, version number and manual run payload.

### Domain Invariants

The owner validates current tenant access, operation permission and state. UI selection and module visibility grant no authority.

### Events / Outbox Side Effects

The UI issues commands only. Workflow owns execution receipts and durable effects.

### Errors / Failure Codes

Missing targets, unavailable reads or rejected mutations are shown as failures. A missing confirmation does not authorize automatic replay.
