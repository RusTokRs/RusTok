# Backend Module Guides

This directory is the backend counterpart to the module UI package guides in
`docs/UI/`.

Read these documents before writing or refactoring module backend code:

- [Backend Module Architecture](./module-backend-architecture.md) - ownership, runtime
  boundaries, foundation crates and FBA/CLI split.
- [Backend Module Implementation](./module-backend-implementation.md) - practical crate
  layout, transport adapters, ports, runtime helpers and forbidden patterns.
- [Backend Module Verification](./module-backend-verification.md) - fast guardrails and
  targeted verification commands.

Start with [the operation and its audience](./module-backend-architecture.md#publishing-a-contract).
The owner publishes domain contracts and owns implementation. Foundation
crates supply shared primitives. The host wires selected implementations.
[External contract evidence](./module-backend-verification.md#external-contract-evidence)
is scoped to the tested profile.

The physical shape is also fixed:

- module domain/application code lives in `crates/modules/rustok-<module>/src`;
- published owner ports and optional gRPC adapters live in the nested `ports/` package;
- module evidence and generated/public contract artifacts live in `contracts/`;
- module-local plans and readiness evidence live in `docs/`;
- optional UI adapters live in `admin/` and `storefront/`;
- optional external command adapters live in module-local `cli/`;
- `apps/server` mounts routes and composes runtime state, but does not own module business
  rules or CLI providers.

Use the foundation crates by boundary: `rustok-api` for shared port primitives,
`rustok-runtime` for executable runtime helpers, `rustok-web` for Axum boundary mapping,
`rustok-fba` for backend provider/consumer metadata and `rustok-cli-core` for command
provider contracts.
