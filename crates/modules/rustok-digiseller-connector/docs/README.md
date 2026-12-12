# DigiSeller Connector native module

## Purpose
Implement the signed DigiSeller callbacks independently of deployment.

## Responsibility Zone
The connector owns callback format, signature and seller payment verification.
Its typed stock gateway leaves store admission, inventory and disclosure audit
with Digital Keys. The legacy standalone launcher supplies the temporary
OAuth/REST gateway. There is no copy of the protocol in the launcher.

## Integration
The project manifest registers the supplier callbacks. The host binds them
to a single configured tenant, checks effective policy, and composes the
native Digital Keys bridge with a real OAuth Service app exchange.
There are no UI routes, migrations, or outbox producers. The native provider
uses the tenant and public OAuth client UUID used by existing receipts.
See the implementation plan for the cutover gate.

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
