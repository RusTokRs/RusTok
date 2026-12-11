# AI Blog Connector

## Purpose
Keep editorial draft generation separate from Blog's authoring and publishing
runtime. Blog remains the authority for all saved posts.

## Responsibility Zone
The connector admits a tenant actor, projects editable draft copy to AI and
maps generated text to Blog commands. It cannot publish a post.

## Integration

### Connecting a capability
The module registers an optional AI draft port. It binds the host's effective
module policy, actor role and Blog owner service. Only Blog writes Blog data.
Build membership is derived from the presence of `ai` and `blog`.

The connector's effective availability requires both owners. Disabling either
owner makes it unavailable without changing connector intent. Re-enabling the
owner restores availability only when the connector is not explicitly disabled.

## Verification
Run the scoped connector, AI and manifest checks in the linked plan.

## Related Documents
- [Runtime contract](../CRATE_API.md)
- [Implementation plan](./implementation-plan.md)
