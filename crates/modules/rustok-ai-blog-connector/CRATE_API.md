# rustok-ai-blog-connector / CRATE_API

## Role
Embedded adapter from the AI editorial-draft port to Blog's owner service.

## Public surface
`AiBlogConnectorModule` supplies native module metadata and registration. The
adapter is private; its consumer contract is `rustok_ai::blog_draft`.

## Primary entry points
`AiBlogConnectorModule::register_runtime_extensions` installs the typed factory
in `HostRuntimeContext`. The factory needs the effective policy reader and the
transactional event bus.

## Platform Capability Bindings
The tenant module policy, persisted actor role and forwarded effective permission
snapshot are all required. `MigrationSource` is empty.

## Domain Collaborations
AI handles provider calls; Blog handles editorial persistence and rich text.
The connector uses the host-selected Blog Taxonomy port for owner commands.

## Minimum Contract Set

### Input DTOs/Commands
Prepare a new draft or read a target draft for editing; save generated plain
text and editorial metadata using the AI-owned DTO. Create and update both use
the retained AI command ID. Update also requires the source Blog revision.
The update receipt acknowledges the committed revision; a subsequent detail
read at another revision is a conflict, not an acknowledgement of that copy.

### Domain Invariants
A write cannot publish or schedule. Published, archived and scheduled posts
cannot be updated by this path. Blog checks the expected version and draft
state during the update. A translation update leaves other locales unchanged.

### Events / Outbox Side Effects
Blog emits the canonical events in its own transaction. The connector does not
publish events independently.

### Errors / Failure Codes
Missing tenant/actor authority, module policy denial, unavailable capability or
a stale target fail closed. Blog errors cross the boundary through redacted
public error descriptions.
