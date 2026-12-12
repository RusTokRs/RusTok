# rustok-digiseller-connector

Optional DigiSeller channel for Digital Keys

## Purpose
Own DigiSeller Supplier API callbacks and marketplace payment verification.
Digital Keys remains the owner of inventory, assignment and disclosure audit.

## Entry points
- The supplier router accepts signed JSON and UTF-8 XML stock and order callbacks.
- The stock gateway interface is bound to one authorized Digital Keys seller and store.
- The temporary standalone feature supplies the existing OAuth/REST gateway.
  The old executable is now only a launcher for this same implementation.
- The native module identity declares a Digital Keys dependency, with no
  migrations, database, UI, or published native HTTP routes.

## Deployment
The connector is not yet mounted in RusToK or selected by shipped profiles.
Keep the [standalone deployment](../../../apps/digiseller/README.md) until the
native path and replay across cutover pass the consolidated verification.

## Verification
- `cargo xtask module lint digiseller_connector`
- `cargo xtask module validate digiseller_connector`
- `cargo check -p rustok-digiseller-connector`
- `cargo test -p rustok-digiseller-connector --lib`

## Documentation
- [Owner contract](./CRATE_API.md)
- [Architecture](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
