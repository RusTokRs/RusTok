# rustok-digiseller-connector

Optional DigiSeller channel for Digital Keys

## Purpose
Native runtime module identity for DigiSeller Connector. No domain capability has been implemented yet.

## Responsibilities
- Own the module identity and its future domain contract.
- Keep domain, persistence and transport implementation absent until an owner
  operation and its invariants have been specified.

## Entry points
- `DigisellerConnectorModule` implements `RusToKModule` and `MigrationSource`.
- No services, persistence tables, business GraphQL/HTTP endpoints or event producers are declared.
- No UI packages requested. No `[provides.*_ui]` live surface is declared.

## Interactions
- Declares Digital Keys as its required runtime owner. No seller API or callback is active in this scaffold.

## Known Limitations / Pending Implementation
- Not selected in shipped manifests. Do not activate for an operator until the legacy adapter has been transferred and verified.
- No live UI route is declared; any requested UI development package is unmounted.
- Compilation, runtime composition and FBA/FFA readiness require separate evidence.
- Track owner operations and verification in [the implementation plan](./docs/implementation-plan.md).

## Verification
- `cargo xtask module lint digiseller_connector`
- `cargo xtask module validate digiseller_connector`
- `cargo check -p rustok-digiseller-connector`
- `cargo test -p rustok-digiseller-connector --lib`

## Documentation
- [Owner contract](./CRATE_API.md)
- [Architecture](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
