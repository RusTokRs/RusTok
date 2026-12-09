# rustok-ai-order-connector / CRATE_API

## Role
Stateless adapter from AI's read-only order status contract to the Order owner.

## Public surface
- `AiOrderConnectorModule`: Optional native module requiring `ai` and `order`.

## Primary entry points
- Runtime extension registration publishes one `SharedAiOrderStatusReaderFactory`.

## Platform Capability Bindings
- Host supplies the embedded database and canonical effective module policy.
- No policy binding means no order reader.

## Domain Collaborations
- Reads a tenant-scoped status through the Order owner's narrow projection.
- Exposes no checkout, payment, or lifecycle command to AI.

## Minimum Contract Set

### Input DTOs/Commands
- AI owns its reader contract, which accepts a trusted actor context and an order ID.
- No create/update/delete commands are advertised.

### Domain Invariants
- A valid authenticated user needs effective tenant-wide Order read permission and active
  AI, Order and connector decisions for the same tenant. Persisted RBAC role
  scope is evaluated independently of the caller’s effective grants; own-row
  customer access does not permit enrichment.
- AI receives only order ID, status, payment/shipping/delivery flags and total.
- No schema, durable data or standalone process belongs to the connector.

### Events / Outbox Side Effects
- None. The operation reads the Order owner's status projection only.

### Errors / Failure Codes
- Missing capability, disabled policy, insufficient permissions and owner read
  errors leave the advisory task without protected Order facts.
