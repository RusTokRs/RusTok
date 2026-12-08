# rustok-workflow

## Purpose

`rustok-workflow` owns workflow automation and execution history for RusToK.

## Responsibilities

- Provide `WorkflowModule` metadata for the runtime registry.
- Own workflow CRUD, execution engine, schedules, webhooks, and execution history.
- Own workflow GraphQL and REST transport adapters for module-facing APIs.
- Keep REST and webhook handlers on narrow `WorkflowHttpRuntime` state, built from `HostRuntimeContext` by module-owned Axum routers.
- Publish the module-owned Leptos admin root page through `crates/modules/rustok-workflow/admin`.
- Keep workflow admin native server functions on `rustok_api::HostRuntimeContext`, not a host-wide `AppContext`, while preserving the parallel GraphQL selected path.
- Publish the typed `workflows:*` and `workflow_executions:*` RBAC surface.

## Interactions

- Depends on `rustok-core` for module contracts, permissions, and shared runtime types.
- Depends on `rustok-api` for shared tenant/auth/request and GraphQL helper contracts.
- Depends on `rustok-tenant` entity contracts for webhook tenant resolution.
- Integrates with Alloy script execution through the `ScriptRunner` abstraction and the
  `alloy_script` step type, without declaring Alloy as a runtime module dependency.
- Exposes its own GraphQL, REST and webhook adapters; `apps/server` acts only as their composition root.
- Keeps webhook ingress as a module-owned transport surface via `controllers::axum_webhook_router`,
  while `WorkflowCronScheduler` remains a separate background runtime path.
- Publishes `emit_event` signals through the host's transactional Events writer.
  The signal and its step completion commit together.
- Declares permissions via `rustok-core::Permission`.
- REST and GraphQL adapters enforce permissions from `AuthContext.permissions` before invoking
  workflow services.
- The default platform RBAC role sets grant `workflows:*` and `workflow_executions:*`
  management to `SuperAdmin` and `Admin`; startup superadmin seeding re-syncs those
  role permissions so newly added workflow permissions are available in local debug stacks.

## Entry points

- `WorkflowModule`
- `WorkflowHttpRuntime`
- `WorkflowService`
- `WorkflowEngine`
- `WorkflowCronScheduler`
- `WorkflowTriggerHandler`
- `graphql::WorkflowQuery`
- `graphql::WorkflowMutation`
- `controllers::axum_router`
- `controllers::axum_webhook_router`
- `admin/WorkflowAdmin` (publishable Leptos admin root page)

## Known Limitations / Pending Implementation

The `delay` step waits in process for at most 60 seconds. Resuming an existing
execution after a durable wait or external signal is tracked in the
[implementation plan](docs/implementation-plan.md#durable-waits-and-resumable-executions).

## Docs

- [CRATE_API.md](CRATE_API.md) — Public API contract, module registration, capability bindings, and domain invariants.
- [Module docs](./docs/README.md)
- [Platform docs index](../../../docs/index.md)
