# rustok-ai-product-connector / CRATE_API

## Role
Stateless adapter from AI's optional catalog read and localized-copy contracts
to the Product owner.

## Public surface
- `AiProductConnectorModule`: Optional native module requiring `ai` and `product`.

## Primary entry points
- Runtime extension registration publishes one `SharedAiProductCatalogFactory`.

## Platform Capability Bindings
- Uses the host-selected Product read runtime; no local fallback is built.
- A writer is available only with compatible read and command profiles.
- No effective module policy reader means no catalogue binding.

## Domain Collaborations
- Reads and projects the same tenant's product through the Product owner.
- Maps copy writes to translations only; Product owns revision checking,
  idempotency, events and persistence.

## Minimum Contract Set

### Input DTOs/Commands
- AI owns its restricted snapshot and copy update; its writer sees no Product
  lifecycle, pricing, variant, metadata, or custom field commands.
- No create/update/delete commands are advertised independently of the copy
  adapter.

### Domain Invariants
- A valid authenticated actor needs Product read permission for enrichment
  and read plus update for copy.
- AI, Product and the connector must be available to the tenant. Copy checks
  admission before generation and again before owner write.
- No schema, records, or standalone process belong to the connector.

### Events / Outbox Side Effects
- Product retains its existing transactional side effects. The connector
  emits no additional events.

### Errors / Failure Codes
- Missing capability, disabled policy, insufficient permissions or a projection
  for an unexpected tenant/product is rejected before use.
- Attribute suggestions may run without protected facts. Product copy cannot
  proceed without a reader and an admitted writer.
