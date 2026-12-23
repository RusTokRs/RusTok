# rustok-workflow

## Purpose

Workflow is the optional platform process runtime. It provides typed Rust
activities and a durable execution journal. The separate
[Automation module](../rustok-automation/README.md) supplies tenant authoring,
templates, webhook ingress and integration steps. Workflow can run alone.

## Responsibilities

- Register `WorkflowModule`, the execution schema and the `workflows:*` and
  `workflow_executions:*` permissions.
- Admit versioned native plans and executable scenarios. Protect native
  definitions against authoring, forced manual execution and version restore.
- Persist process progress, timers, signal addresses, retries, cancellation,
  compensations, step receipts, event identity and cron claims.
- Publish workflow signals with their completed step receipts. Preserve
  uncertain outcomes for investigation.

## Interactions

Domains provide their own typed activities through
[rustok-workflow-ports](ports/README.md). The host builds the registry,
supplies the transactional event bus and runs the supervised worker. The
Leptos and Next.js operator surfaces inspect the same execution IDs.
Scenario authoring uses the existing permission resources and requires the
authoring module to be installed and enabled.

## Entry points

- `ProcessFactory`, `ProcessPort`, `ActivityRegistry` and `ProcessPlan` in the
  [public process contract](ports/src/process.rs).
- `WorkflowEngine`, `WorkflowService`, `WorkflowTriggerHandler` and
  `WorkflowCronScheduler` for embedded execution.
- `graphql::WorkflowQuery`, `graphql::WorkflowMutation` and
  `controllers::axum_router` for administration and execution control.
- [Leptos operator package](admin/README.md) and
  [Next.js operator package](../../../apps/next-admin/packages/workflow/README.md).

## Known Limitations / Pending Implementation

The [contract package](docs/implementation-plan.md#contract-package) still
requires server and storage dependencies for its embedded factory.

The executable model is a linear plan with explicit inverse actions.
Cron uses its own fenced firing path with inline waits up to 60 seconds.
The non-cron continuation worker uses the `workflow_cron_enabled` background
worker setting. An archived or unconfirmed external outcome needs owner
evidence. The runtime cannot guarantee exactly-once delivery to an arbitrary
third party.

## Docs

- [Public API contract](CRATE_API.md)
- [Runtime and recovery guide](docs/README.md)
- [Implementation plan and verification](docs/implementation-plan.md)
- [Architecture decision](../../../DECISIONS/2026-12-22-workflow-and-automation.md)
- [Platform documentation](../../../docs/index.md)
