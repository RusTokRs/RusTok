# DigiSeller Connector native module

## Purpose
Define the native runtime identity of the digiseller_connector module.

## Responsibility Zone
Only `src/module.rs` composes the module registration metadata.
Digital Keys owns stock, assignment and disclosure. The connector must not create a second owner or store.

## Integration
The module can be registered by the platform runtime; it contributes no
business transport, active UI routes, migrations, outbox producers or external capability adapters.
No UI packages requested.

### Connecting a capability

Start in the owner command or query. When it needs a platform capability:

1. Use the [platform integration guide](../../../../docs/backend/module-backend-implementation.md#connecting-platform-capabilities)
   to select the canonical library, owner contract and file. It covers cache,
   RBAC, relational Index, Search, Media, outbox, i18n and Page Builder / Fly.
2. Keep pure invariants in `src/domain/` and the use case in `src/services/`.
   Put any required provider adapter in `src/integrations/<provider>.rs` and its
   module-local registration in `src/module.rs`. Update `Cargo.toml`,
   `rustok-module.toml` and the selected runtime composition when required by
   that contract.
3. Document the operation, typed context, authority, transaction boundary and
   failure behavior in [the implementation plan](./implementation-plan.md).
   Keep a short source comment where the binding or ordering needs explanation.
4. Verify the owner operation through the selected provider and exercise the
   relevant denial, rollback, invalidation or retry paths. Retain exact commands
   and results for the applicable reference gates.

## Verification
- `cargo xtask module lint digiseller_connector` — static source architecture
- `cargo xtask module validate digiseller_connector` — publish metadata and composition
- `cargo check -p rustok-digiseller-connector` and `cargo test -p rustok-digiseller-connector --lib` — Rust evidence

## Related Documentation
- [Owner implementation plan](./implementation-plan.md)
- [Backend contract](../../../../docs/backend/module-backend-implementation.md)
