# AI Media Connector

## Purpose

This embedded connector translates the AI-owned sink contract into Media's
localized upload operation. The AI runtime checks admission before inference.
The connector checks it again immediately before the owner write. Both checks
use one tenant and the authenticated operator; neither derives authority from
provider output.

## Responsibility Zone

The connector adapts the two owner contracts; it owns no durable data.

## Integration

### Connecting a capability

The native module registers an image sink factory through runtime extensions.
The host supplies embedded storage and the canonical Modules policy reader.
Without either, no sink is created. The selected target requires both owner
modules and their active tenant policy plus activation of the connector.

The existing Media transaction owns asset, blob, translation and translation
evidence. The connector does not create migrations, duplicate provider logic
or publish any UI surface. See the [implementation plan](./implementation-plan.md)
for release and runtime limits.


## Verification

Run the connector fixture and native module contract checks in the linked plan.

## Related Documents

- [CRATE_API](../CRATE_API.md)
- [Implementation plan](./implementation-plan.md)
