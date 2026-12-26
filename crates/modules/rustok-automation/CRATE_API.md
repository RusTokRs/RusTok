# rustok-automation / CRATE_API

## Role

Automation turns tenant-authored scenarios into executable Workflow drafts.

## Public surface

The module publishes AutomationQuery, AutomationMutation and a signed webhook
route. The catalog contains a manual approval filter and a daily UTC signal.

## Primary entry points

AutomationModule registers condition, HTTP and transform providers. The
GraphQL adapter offers workflowTemplates, createWorkflowFromTemplate and
generateWorkflowFromDescription. Generation requires a tenant-scoped ScenarioGenerator registered by its
owner through runtime extensions. Script and notification adapters are not
registered in the stock distribution.

## Platform Capability Bindings

The runtime uses Workflow ScenarioFactory and StepProviders from
`rustok-workflow-ports`. The GraphQL adapter obtains a `ScenarioDraftWriter`
for the authenticated request before invoking a generator. No storage
migration or separate queue is required.

Custom script and notification providers now receive `rustok_api::PortContext`
under the existing names `ScriptInvocation` and `NotificationScope`.
Use `actor` and `idempotency_key` in place of `actor_id` and `effect_key`.
Journaled steps carry a stable key. Generation has no journal key.
Providers must authorize their operation independently.

## Domain Collaborations

The platform `WebhookRouteFactory` resolves an active destination.
Automation enforces a five-second deadline and rejects missing or nil
destinations before dispatch. Workflow verifies
the signature over the original bytes against its persisted secret and dispatches the selected plan.
A missing routing or Workflow binding returns unavailable; repeated signature
headers are refused. Condition comparisons require a value for eq/ne and
do not approve a missing context field. HTTP validates typed options before
network access, pins public DNS, refuses redirects and avoids URL-bearing
errors in the execution journal. The public Workflow step contract validates
static configuration and live provider authorization for the whole plan
before dispatch. Runtime inputs and DNS remain independently checked at use.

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
