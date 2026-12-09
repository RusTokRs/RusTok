# rustok-ai-order-connector

The optional native connector lets AI enrich advisory order tasks with an
authoritative status. AI and Order do not depend on each other. When both owners
are selected, the reviewed build composition includes the connector automatically.
Shipped profiles default to enabling it alongside Order; effective policy still applies.

The connector checks effective module policy and tenant-wide Order read permission before
reading the same tenant's status. It never gives AI a checkout or write port.
Missing or unavailable enrichment leaves the task advisory, with no protected
Order facts supplied to inference.

## Known Limitations / Pending Implementation

- Embedded Order status only; no separate-process transport is claimed.
- Tenant activation and admitted release rollout are distinct from source
  composition. The connector does not change installed deployments.
- Orders and all related data remain owned by Order, even if the connector
  disappears from a later composition.

See [the owner contract](./CRATE_API.md) and [implementation plan](./docs/implementation-plan.md).
