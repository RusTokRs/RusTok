# Blog

Blog owns localized articles, their publication lifecycle and public visibility.
Use the `rustok-blog-ports` crate to consume the published article and editorial
draft contracts. Use this crate to compose the embedded owner. The default
`server` feature exposes its domain services and transports; `runtime` adds
host-scheduled work.

## Public surface

| Entry point | Use |
| --- | --- |
| `BlogModule` | Register the owner, migrations, listeners and contributions. |
| `PostService`, `CategoryService`, `TagService` | Change or query state in an admitted storage scope. |
| `CommentService` | Act on a Blog target through the selected Comments provider. |
| `BlogQuery`, `BlogMutation`, `controllers::axum_router` | Compose the GraphQL schema or REST router. |
| `BlogWidgetService` | Discover widget schemas, validate props and preview tenant-authorized data. |
| `BlogPublicError` | Map owner failures to a public response. |

The state machine is shared by manual and scheduled publication.

```rust
# #[cfg(feature = "server")]
# {
use rustok_blog::BlogPostStatus::{Archived, Draft, Published};

assert!(Draft.can_transition_to(Published));
assert!(Published.can_transition_to(Archived));
assert!(!Archived.can_transition_to(Published));
# }
```

## Platform Capability Bindings

Blog registers with Modules and provides its migrations to the host.
The host binds the request storage, actor and channel. Services receive the
admitted `StorageScope`. The scheduler must retain current admission through
the write transaction. Blog couples durable publication with owner writes
through the Events publisher. The manifest declares Content, Taxonomy, Events
and Channel as lifecycle dependencies.

## Domain Collaborations

Canonical tag identity now lives in shared `rustok-taxonomy`. Blog keeps `blog_post_tags` as the module-owned relation table.
Taxonomy also owns localized category identity, route history and hierarchy.
Blog owns membership, settings and attachment policy. Blog validates
`channel_slugs` through the Channel participant in the write transaction and
enforces channel visibility on public reads. Comments owns threads and
moderation. SEO, Search, Reactions, Newsletter and Page Builder consume
registered Blog projections and contributions.

## Minimum Contract Set

### Input DTOs/Commands

Use the public DTO definitions for current fields. A localized creation needs
its own title, canonical rich-text document and explicit locale. An edit names
its expected revision. Nullable fields distinguish omission, set and clear.
A scoped published read returns absence for unknown, unpublished or hidden
articles. Storage entities are private. Cross-owner conversions call the typed
commands in `ports` in their existing transaction.

### Domain Invariants

The article slug is shared across locales. A translation write never adopts
fallback text. Public reads enforce publication, storage and channel scope
before returning article copy. Draft preview requires a live credential, an
enabled module and a draft post. Moving out of draft revokes its credentials.
Publishing, editing copy and moderating comments require their own authority.
Tag and comment projections do not advance the article business revision.

### Events / Outbox Side Effects

A committed command persists owner changes, the associated events and any
operation receipt atomically. Replaying the same command returns its original
acknowledgement. Comment lifecycle events invalidate the derived count. Blog
reads the approved count from Comments and fences the projection write using
the post's projection revision.

### Errors / Failure Codes

Invalid input, permission denial, missing resources and conflicts remain
distinct at the transport boundary. Internal storage failures are redacted.
Only an owner-confirmed failure receipt establishes a durable command rejection.
An interrupted request or a denied follow-up read leaves the caller responsible
for recovering the original command.

## Replayable post creation

Allocate one non-nil command UUID per logical creation. REST uses
`command_id`; GraphQL uses `commandId`. Retain the complete input. Current
authority is checked before receipt lookup. Reusing a key with different
input conflicts. A completed replay returns the original post ID, even after
deletion, without creating another post or event.

## Replayable post editing

Submit the command UUID, expected predecessor revision and original patch.
A committed replay acknowledges the original result even after another edit.
A stale new edit can return a durable rejection. GraphQL distinguishes
this with `extensions.outcome = "rejected"`; REST callers retain the original
command after an uncertain error. Detail reload is separately authorized.
The editorial draft port follows the same identity and revision discipline and
cannot publish or schedule.

The [developer guide](https://github.com/RusTokRs/RusTok/tree/main/crates/modules/rustok-blog/docs)
covers the publishing workflow, storage, transports, client packages and tests.
