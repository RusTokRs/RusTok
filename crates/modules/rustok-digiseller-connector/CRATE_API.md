# rustok-digiseller-connector / CRATE_API

## Role
Stateless DigiSeller Supplier API adapter for Digital Keys.

## Public surface
- DigisellerConnectorModule: optional module identity and Digital Keys dependency.
- SupplierConfig and supplier_router: configuration and signed callback router.
- StockGateway and its typed arguments/results: the connector's stock dependency.
- standalone::from_env: temporary launcher wiring with the standalone feature.

## Primary entry points
The legacy process mounts /supplier/stock and /supplier/order. The connector
does not register routes in the RusToK host yet.

## Platform Capability Bindings
No migrations, database or UI. The temporary standalone gateway uses existing
OAuth Service app permissions and Digital Keys store binding.

## Domain Collaborations
Digital Keys owns available balances, invoice receipts, key allocation and audit.
The DigiSeller seller API is the source for paid purchase, product and quantity.

## Minimum Contract Set

### Input DTOs/Commands
Signed stock and order callbacks in JSON or UTF-8 XML. No create/update/delete commands are advertised
as standalone RusToK module APIs.

### Domain Invariants
Verify signature and paid purchase before delivery. Look up the existing
receipt first. Never create a receipt for a purchase DigiSeller reports already
delivered. Return only the audited keys for the same invoice line and quantity.

### Events / Outbox Side Effects
The connector does not publish events or write owner tables directly.

### Errors / Failure Codes
Invalid signatures and mismatched purchases fail closed. Pending payment or
issuance returns no goods; unexpected upstream failures remain HTTP errors.
