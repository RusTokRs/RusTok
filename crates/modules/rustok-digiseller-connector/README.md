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
- The native module declares a Digital Keys dependency. It has no migrations,
  database, UI, or independent listener.

## Digital Case integration

Build RusToK with [modules.digital-case.toml](../../../modules.digital-case.toml).
Digital Case includes this adapter; there is no separate DigiSeller build.
Core does not compile it. In Digital Case it can be disabled by tenant policy,
or omit the tenant binding to leave its callbacks unmounted.

1. Enable OAuth Service apps. Set DIGISELLER_TENANT_ID to the intended RusToK
   tenant UUID. Keep the existing RUSTOK_CLIENT_ID, RUSTOK_CLIENT_SECRET and
   RUSTOK_STORE_ID and the same RUSTOK_DIGITAL_KEY_STORES entry (including
   previously authorized pools). Do not create a replacement app at cutover.
2. Copy the DigiSeller seller, supplier signature and product settings from
   the [standalone deployment](../../../apps/digiseller/README.md). RUSTOK_ORIGIN
   and DIGISELLER_BIND are not used by the native path. Use the deployment's
   secret provider; do not commit values.
3. The server serves POST /supplier/stock and POST /supplier/order on the bound
   tenant origin. It rejects other tenants and does not serve the callbacks
   when the connector or Digital Keys is disabled in tenant policy. Do not log
   or cache these callback payloads.
4. In staging, verify a paid order and a retry of an already issued order from
   the previous service before changing any production supplier URL. Keep
   the old launcher available until the consolidated verification passes.

## Known Limitations / Pending Implementation

Digital Case selects both owners but omits the adapter's required
`digital_key` edge in the project manifest. The [owner plan](docs/implementation-plan.md#local-work-phases)
tracks early validation and tenant cutover.

## Verification
- `cargo xtask module lint digiseller_connector`
- `cargo xtask module validate digiseller_connector`
- `cargo check -p rustok-digiseller-connector`
- `cargo test -p rustok-digiseller-connector --lib`

## Documentation
- [Owner contract](./CRATE_API.md)
- [Architecture](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
