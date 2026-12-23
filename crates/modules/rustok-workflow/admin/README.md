# rustok-workflow-admin

## Purpose

Leptos admin package for workflow.

## Responsibilities

Inspect process definitions, step policies, execution and version history. The journal is owned by Workflow. An operator may look up a pending wait for a selected execution. Managing a run requires `workflows:manage`. A signal addresses the current step and execution, and cancellation requires confirmation. After the worker is stopped and the effects have been verified, a human manager can supply evidence to close an interrupted non-cron run as failed. Its review displays the operator ID and closure time. The workspace never edits process definitions.

## Entry points

`WorkflowAdmin` uses the logical route `/modules/workflow`. The embedded host mounts it at `/admin/modules/workflow`. Use ?workflow_id=<uuid> to select a process.

## Interactions

The host registers the package from the admin UI manifest. Selection uses the workflow_id query key. The server function accepts typed operations and uses the authenticated GraphQL contract for journal and scenario operations. CSR uses the same operations directly. Mutations need hydration or CSR. The native list uses WorkflowService with HostRuntimeContext, the matching actor and tenant, an enabled module and workflows:list.

See [CRATE_API.md](CRATE_API.md) for the client contract.
