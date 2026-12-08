# RusToK MCP Admin

Leptos admin package for the MCP control plane.

## Responsibilities

- Expose MCP-owned operator views.
- Preserve SSR and hydration parity.
- Delegate native reads and writes to the MCP owner management port.

## Interactions

The package consumes `rustok-mcp` and shared platform contracts. The admin host supplies authentication, tenant, route, and locale context.

## Entry points

- `src/lib.rs` — public route and component exports.
- `src/core.rs` — framework-neutral presentation contracts.

## Documentation
- [CRATE_API.md](CRATE_API.md)

See the [MCP documentation](../docs/README.md) and the [module UI guide](../../../../docs/UI/module-package-implementation.md).

The owner exports the `/mcp` route component and sidebar link. Both use the current
verified user's effective `mcp:manage` permission, not a tenant module slug.
Native/GraphQL requests still enforce their own permission and scope checks.
