# Automation

## Request and execution context

Workflow binds draft storage and author identity once for the request.
A step obtains its provider context from the execution journal. The actor
and replay key cannot be supplied by scenario input. See the
[provider contract](../CRATE_API.md#platform-capability-bindings).

## Purpose

Automation lets an authorized tenant administrator assemble a linear scenario
from supported steps and run it through [Workflow](../../rustok-workflow/docs/README.md).
The [decision](../../../../DECISIONS/2026-12-22-workflow-and-automation.md)
defines the split. Platform processes can run with Automation absent.

## Installation and access

Select both modules in the distribution, migrate Workflow and enable Workflow
before Automation for each tenant. Deploy the matching admin bundle. Confirm
that the template catalog is accessible only for the enabled tenant. Use the
existing workflows permissions for definition management and execution and
workflow_executions permissions for inspection. A catalog entry grants no rights.

## Responsibility Zone

Start from a template as a draft. Check its trigger selector, review every
step and configure the destination before activation. A manual launch takes
the caller's context. An event trigger matches its exact event name. A cron
trigger uses a UTC expression. A webhook needs a tenant slug, a configured
endpoint slug and a secret. Treat webhook input as untrusted data. An incoming
payload cannot choose its tenant or grant permission to call a domain service.

Order steps explicitly. A condition compares a context field with a JSON value.
A false condition can stop the chain. Dispatch an HTTP step only to an approved
public destination. Use a workflow signal to connect independently managed
processes. Never put secrets in a template, example context or error message.
Execution context is persisted. Limit read access accordingly.

## Try a draft

In Next.js open `/dashboard/automation`. In Leptos open
`/modules/automation/templates`. Choose **Route approved requests**.
The equivalent GraphQL operations use the existing Workflow field names.
Run each operation separately and supply the preceding ID as a variable.

```graphql
mutation Draft {
  createWorkflowFromTemplate(templateId: "manual-approval", name: "Review")
}

mutation CheckCondition($id: UUID!) {
  triggerWorkflow(id: $id, force: true, payload: { approved: false })
}

query Inspect($execution: UUID!) {
  workflowExecution(executionId: $execution) {
    status
    stepExecutions { status }
  }
}
```

Use the draft ID for `$id` and the returned execution ID for `$execution`.
The forced launch runs a draft and requires execution authority. The false
branch completes with one successful step and emits no event. The true branch
needs a transactional event writer and emits `automation.request.approved`.
The separate **Daily signal** template uses 09:00 UTC and requires an
active definition and the supervised Workflow scheduler.

A transform such as `{"from":"/payload/count","to":"count"}` copies a typed
JSON value to a new context field. Existing destinations and missing source
paths are errors. The webhook router accepts POST at
`/webhooks/{tenant_slug}/{webhook_slug}` with `x-webhook-signature`.
The host resolves the first path segment through `WebhookRouteFactory`.
Only an exact active destination reaches Workflow. Sign the original body bytes. Reformatting a JSON body changes the signature.

## Operation and withdrawal

Inspect the execution ID in Workflow after launch. A failed step with a
confirmed failure can use the configured failure policy. An external request
with a lost response needs evidence from the destination. Do not run it again
until the owner has accounted for the first attempt. Pause scenarios before
disabling the module. Inspect outstanding effects, keep Workflow and its
journal installed and revoke the Automation tenant binding. Re-enable only
after reviewing old definitions and deployed providers.

## Integration

Automation publishes a step provider and an authoring surface. Workflow
persists executable definitions and their versions, schedule cursors, run
history, step receipts and waits. No Automation table, private-table query,
independent timer, polling queue or execution retry loop is required.

## Known limitations

The initial catalog covers linear scenarios. There is no arbitrary Rust
dispatch, stored credential vault, graph editor or automatic connector
discovery. Notification and script steps require actual senders or runners.
A missing integration cannot substitute a successful action.

## Verification

Run `cargo test -p rustok-automation --lib` and `cargo xtask module validate automation`.
From `apps/next-admin` run `npm run test:workflow`. Use a manual approval
draft with `{"approved":false}` to check that no signal is emitted and
`{"approved":true}` to check transactional signal delivery. Review the
execution in Workflow. Test revoked access with a second enabled tenant.

## Related Documentation

See the [public contract](../CRATE_API.md), the [Workflow process contract](../../rustok-workflow/ports/README.md) and the [implementation plan](implementation-plan.md) for validation and rollout.
The [use-case matrix](use-case-matrix.md) records product scope and pilot candidates.
The [platform use-case catalog](platform-use-cases.md) records external examples and the scope of their public evidence.
