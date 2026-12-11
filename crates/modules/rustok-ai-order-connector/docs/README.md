# AI Order Connector

## Purpose
Translate AI's narrow read contract into the Order owner's embedded status
projection. Keep order analytics and recommendations advisory.

## Responsibility Zone
The connector owns no database schema, order state or UI. It checks read
permission and effective module decisions, delegates to Order and maps the
projection without exposing checkout or mutation methods.

## Integration

### Connecting a capability
The module registers an AI order status reader factory through runtime
extensions. The host supplies the database and canonical effective policy
reader. Reviewed membership derives from selecting both owners.

The connector's effective availability requires both owners. Disabling either
owner makes it unavailable without changing connector intent. Re-enabling the
owner restores availability only when the connector is not explicitly disabled.

## Verification
Run the scoped connector, advisory AI and manifest checks in the linked plan.

## Related Documents
- [CRATE_API](../CRATE_API.md)
- [Implementation plan](./implementation-plan.md)
