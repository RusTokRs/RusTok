# AI Product Connector

## Purpose
Keep catalogue enrichment and localized copy separate from AI and Product
runtime implementations. Product remains the authority for all saved facts.

## Responsibility Zone
This connector checks tenant module and caller permissions, restricts the
projection handed to AI and maps copy writes to the owner's translation-only
command payload.

## Integration

### Connecting a capability
The module registers an AI catalogue factory via runtime extensions. The host
supplies the effective policy reader and its selected Product runtimes. A
missing or mismatched command runtime leaves read-only enrichment available.

The connector's effective availability requires both owners. Disabling either
owner makes it unavailable without changing connector intent. Re-enabling the
owner restores availability only when the connector is not explicitly disabled.

## Verification
Run the connector, AI and manifest checks in the linked plan.

## Related Documents
- [CRATE_API](../CRATE_API.md)
- [Implementation plan](./implementation-plan.md)
