# rustok-automation / CRATE_API

## Role

Automation turns tenant-authored scenarios into executable Workflow drafts.

## Public surface

The module publishes AutomationQuery, AutomationMutation and a signed webhook
route. The catalog contains a manual approval filter and a daily UTC signal.

## Primary entry points

AutomationModule registers condition, HTTP and transform providers. The
GraphQL adapter offers workflowTemplates, createWorkflowFromTemplate and
generateWorkflowFromDescription. Generation requires an actual script runner.

## Platform Capability Bindings

The runtime uses Workflow ScenarioFactory and StepProviders from
`rustok-workflow-ports`. No storage migration or separate queue is required.

## Domain Collaborations

The tenant reader resolves active webhook destinations. Workflow verifies
the signature against its persisted secret and dispatches the selected plan.

## Minimum Contract Set

### Input DTOs/Commands

Template ID and draft name, a bounded description or a signed webhook body.
Transform accepts a JSON pointer in `from` and an unused field name in `to`.

### Domain Invariants

Both modules must be enabled. Template publication is atomic. A scenario
cannot invoke a native process activity. The catalog contains no credentials.

### Events / Outbox Side Effects

The Workflow owner commits signal receipts and outbox events. HTTP actions
can have external effects and require reconciliation after an ambiguous send.

### Errors / Failure Codes

Invalid signatures fail with `workflow_webhook_unauthorized`. Missing bindings,
unsupported steps, failed generation and invalid drafts report failure.
