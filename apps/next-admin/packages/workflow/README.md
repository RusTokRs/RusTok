# @rustok/workflow-admin

## Purpose

Next.js admin package for workflow.

## Responsibilities

Inspect process definitions, step policies, execution and version history. The journal is owned by Workflow. An operator may look up a pending wait for a selected execution. Managing a run requires `workflows:manage`. A signal addresses the current step and execution, and cancellation requires confirmation. After the worker is stopped and the effects have been verified, a human manager can supply evidence to close an interrupted non-cron run as failed. Its review displays the operator ID and closure time. The workspace never edits process definitions.

## Entry points

`WorkflowsPage and WorkflowDetailPage` at `/dashboard/workflows`. Use /dashboard/workflows/<workflowId> to select a process.

## Interactions

The host composes the package through the module registry. Dashboard requests carry the expected session ID and tenant scope to the shared GraphQL gateway.

See [CRATE_API.md](CRATE_API.md) for the client contract.
