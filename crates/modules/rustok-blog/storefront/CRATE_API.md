# Crate API: rustok-blog-storefront

## Public surface

### UI Components
- `BlogView`: Root storefront component rendering published blog posts and post details.
- `BlogDraftPreview`: Storefront draft preview screen resolving unpublished drafts via token fragments or input.
- `BlogDiscussion`: Storefront discussion island composing the Comments-owned reply editor, approved threaded comments and Reactions-owned controls. Exported with `comment-island`.
- `BlogDiscussionProps`: Serializable exact SSR owner snapshot for that island, including positive post revision, content locale and UI locale.

### Feed Transports
- `render_rss_feed`: Renders native RSS 2.0 feed xml for published posts.

## Platform Capability Bindings
- Fluid Frontend Architecture (FFA) storefront package for `rustok-blog`.
- Dual-path read access: native server functions in SSR/hydrate, GraphQL queries in CSR/headless.
- Internationalization via `rustok-ui-i18n` with package-owned translations (`en`, `ru`).
- Comments integration via `rustok-comments-storefront-support`.
- Search integration via `rustok-search-storefront`.
- Reactions integration via `rustok-reactions-storefront`; Blog supplies its exact producer revision and does not maintain a shadow counter.

## Domain Collaborations
- Collaborates with `rustok-blog` domain services for post catalog queries.
- Coordinates with `rustok-comments` for loading approved post comments.
- Integrates with `rustok-channel` and `rustok-tenant` for visibility and tenancy context.

## Minimum Contract Set

### Input DTOs/Commands
- `BlogView`: Entrypoint storefront view mounting blog listings or post detail view.
- Comment submission command dispatched to Comments capability. Interactive comment Action, reply and draft state belong to the rendered Auth scope; a replacement generation remounts the thread while the actor/payload-keyed unresolved journal remains mount-local. Stale callbacks and receipts cannot publish into the new scope.

### Domain Invariants
- Only published posts visible to the current channel are rendered.
- Comment moderation status strictly respected: only approved comments are displayed.
- Zero business logic inside UI view templates; pagination, routing, and view mapping live in `core`.

### Events / Outbox Side Effects
- Emits comment creation requests bound to specific blog post identities.

### Errors / Failure Codes
- Missing or unpublished posts surface safe 404 or empty states without throwing panics.
- Transport failures display accessible error alerts.

