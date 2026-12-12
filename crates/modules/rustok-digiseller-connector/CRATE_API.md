# rustok-digiseller-connector / CRATE_API

## Role
Stateless DigiSeller Supplier API adapter for Digital Keys.

## Public surface
- DigisellerConnectorModule: optional module identity and Digital Keys dependency.
- SupplierConfig and supplier_router: configuration and signed callback router.
- StockGateway and its typed arguments/results: the connector's stock dependency.
- standalone::from_env: temporary launcher wiring with the standalone feature.

## Primary entry points
The same /supplier/stock and /supplier/order callbacks are available in the
legacy process or in the opt-in RusToK project build with an exact tenant binding.

## Platform Capability Bindings
No migrations, database or UI. The native gateway invokes the canonical OAuth
Service app exchange and revalidates persisted authority on stock operations.
Both gateways use the same Digital Keys store binding and receipt identity.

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
