# rustok-blog / CRATE_API

## Native storage contract

Pass the admitted `StorageScope` to owner services. Native callers of
`get_post_by_token_in_scope` must supply the same scope as the request.
CLI discovery returns ordered scopes from `scheduled_post_scopes` and
`expired_token_scopes`. `ScheduledPublishAdmission::admit` receives a scope
and the open transaction.

This changes Rust signatures and removes `tenant_id` from Blog post, category
and tag responses (including serialized REST responses) and the published
article projection. Consumers must retain the request binding independently.
GraphQL keeps existing `tenantId` input names for consistency checks. Native
admin command receipts and saved browser journals retain their serialized keys.

## Role

`rustok-blog` is the canonical native-module reference owner for Blog posts,
Blog Category membership/settings, Blog-owned post/tag/channel relations and the
Blog-side Comments integration.

REST, native Admin and storefront adapters use the host's effective Modules
policy for admission. Blog uses the resolved request identity for its own
records, permissions and channel checks. It never chooses the workspace.

Persistence entities are **not** public API. Consumers use owner DTOs, services,
transport roots, or explicit ports. The orchestration bridge executes via typed owner
in-transaction commands (`create_promoted_post_in_tx`, `load_post_for_demotion_in_tx`,
`delete_demoted_post_in_tx`, `ensure_blog_category_exists_in_tx`,
`ensure_blog_slug_unique_in_tx`, `load_post_tag_names_in_tx`,
`sync_promoted_post_tags_in_tx`) exposed through `ports`
and `services::orchestration`, resolving finding L-4 with zero entity leakage.

Content conversions enter `ports::lock_tag_attachments_writer_in_tx` before
creating, loading for demotion or deleting Blog posts. The same transaction
must cover Taxonomy tag handling, Blog links, and their usage projection.
Callers pass their selected `TransactionalEventBus` to the owner commands
that publish events. The host injects the same publisher into Blog listeners.
Promotion resolves tags through the same Blog policy as post creation and
requires `tags:create` when a label needs a new Blog term. Demotion reads and
removes tags through the Blog provider and refreshes usage in the owner
transaction. The Blog delete command also removes every Blog-owned alias and
publishes `UrlAliasPurged` before deleting the source row, then emits
`BlogPostDeleted` and `TargetDeleted` in the same transaction. The
orchestration bridge installs the canonical redirect to the destination only
after that owner cleanup. PostgreSQL route writes and post deletion share a
target-row lock; SQLite serializes writers. Blog-to-Forum demotion maps only
`published` to `Open` and `archived` to `Archived`; draft (including scheduled)
posts are rejected rather than silently becoming public Forum topics. Conversion
with existing comments/replies remains blocked until the canonical richtext
contract can be transferred losslessly.

## Public surface

`load_blog_post_stats_snapshot` returns total, current and previous counts of
persisted Blog posts created for one tenant, across all statuses, in one statement.
It is the dashboard reporting reader; the caller admits analytics access.

Deliberate public modules/facades:

- `controllers` and `openapi` — owner HTTP/OpenAPI surface;
- `dto` — owner command/query/response contracts;
- `error` — `BlogError`, `BlogPublicError`, `BlogResult`;
- `graphql` — `BlogQuery`, `BlogMutation`, schema data attachment;
- `migrations` — module migration source;
- `services` — owner service types;
- compatibility facades `richtext`, `state_machine`, and
  `public_comments_snapshot`.

`entities` is crate-private. Direct cross-crate SeaORM access is not supported;
cross-module transactions interact exclusively through typed in-transaction commands.

Primary entry points:

- `BlogModule`
- `PostService`
- `CommentService`
- `CategoryService`
- `TagService`
- `CommentsThreadPort`
- `BlogQuery` / `BlogMutation`
- `controllers::axum_router`

`PostService::get_post_by_slug_on_channel` validates tenant and read scope and
applies publication and channel visibility before building translations. The
[published read port](ports/CRATE_API.md) exposes the public result to the
storefront. Missing, unpublished or channel-hidden posts are absent from that
result. SEO resolution and editorial reads use the same underlying service.

## Platform Capability Bindings

- **Core Module Registration**: Exposes `BlogModule` implementing `RusToKModule` (slug `"blog"`, dependencies `["content", "taxonomy", "events", "channel"]`) and `MigrationSource`.
- **Domain Services**:
  - `PostService`: Post lifecycle, draft preview tokens, scheduled publishing, search projection, and bulk post operations.
  - `services::SharedScheduledPublishAdmission`: mandatory host policy fence for scheduled writes; the provider holds tenant and Modules authority through the caller's mutation transaction. The selected owner must still be in the serving composition and match any explicitly declared version. Blog commits the publication and its outbox event together.
  - `PreviewTokenService::cleanup_expired`: Tenant-scoped retention; `services::MAX_PREVIEW_TOKEN_CLEANUP_BATCH` is the canonical maximum per call for operational adapters.
  - `CategoryService`: Blog-owned Category membership, extension settings, and taxonomy-synchronized localized hierarchy.
  - `TagService`: Blog-owned tag attachment and usage projections over taxonomy terms.
  - `CommentService`: Neutral thread integration via `CommentsThreadPort` with optimistic validation and compensating deletion.
- **Runtime Extensions & Capabilities**:
  - Registers `BlogSeoTargetProvider` via `rustok-seo-targets`.
  - Registers `BlogReactionSubjectProviderFactory` via `rustok-reactions-embedded` and implements `rustok-reactions-ports`.
  - Registers `BlogTaxonomyTranslationOwner` via `rustok-taxonomy`.
  - Registers `BlogSearchProjectionSourceFactory` via `rustok-search-embedded`.
  - Registers event listeners for comment projection and target deletion route retirement.
  - Registers scheduled publish, preview token cleanup, and route reconciliation work handlers.

## Domain Collaborations

- **`rustok-content-richtext` / `rustok-api::locale`**: Portable Content policy and canonical locale selection. Blog derives canonical post routes from its slug and owns retired-route redirects through `BlogPostRouteOwner`.
- **`rustok-taxonomy`**: Shared taxonomy terms and category localization projection for blog category and tag relations.
- **`rustok-comments-ports`**: Consumed through `CommentsThreadPort` facade; provides thread moderation, comment counts, and public comment snapshots.
- **`rustok-reactions-ports` / `rustok-reactions-embedded`**: Provides reaction subject metadata and reaction availability checks.
- **`rustok-seo-targets`**: Resolves post and category SEO targets and metadata.
- **`rustok-channel`**: Channel module binding and public post visibility allowlists.
- **Events** supplies the publisher for post lifecycle changes, orchestration,
  tag changes and listener follow-up events.

## Replayable post creation

`PostService::create_post` requires a non-nil `CreatePostInput.command_id`;
REST JSON uses `command_id`, GraphQL uses mandatory `commandId: UUID!`.
Allocate this identity once per logical creation and preserve the complete input
until its outcome is established. The existing Outbox owner-operation receipt is
scoped by tenant, current author and operation, with the immutable input hash.
Current Create/Publish authority is checked before receipt lookup. Reusing a key
with different input returns a conflict. A completed receipt returns the original
UUID even after the post is deleted, without a new read grant or side effects.

The creation transaction owns all rows, routes, relations, outbox events and receipt
completion. Confirmed rollback permits a retry after infrastructure failure; a
failed rollback retains the fenced lease for canonical recovery. Only a durable
failed receipt becomes `BlogError::CreationRejected`. GraphQL exposes this as
`extensions.outcome = "rejected"`; native admin uses `BlogPostCreationOutcome`.
An ordinary error (including permission loss before receipt lookup) is unresolved
and does not authorize a new logical creation. REST retains its ordinary public
error envelope; REST callers must preserve the key on errors.

`PostService::update_editorial_draft` requires a non-nil caller command ID
and positive source revision. Its receipt binds tenant, actor, target, operation
and immutable input. It returns the originally committed revision, not a new
detail snapshot. Current Update/Own authority is checked before replay; receipt
lease ownership precedes the shared tag/post transaction locks, and the draft
mutation, events and receipt complete atomically. Rejection is durable only
after rollback. The AI adapter must refuse to identify a newer post revision as
the result of the earlier command.

## Replayable post editing

`PostService::update_post` takes a non-nil caller command ID in addition to the
tenant, target, actor and `UpdatePostInput` patch. REST accepts the flat
`UpdatePostCommand` JSON envelope with mandatory `command_id`, and GraphQL
requires `UpdatePostInput.commandId: UUID!`. Native admin passes the same
command ID, expected actor/tenant scope, source revision and immutable patch.
All three transports acknowledge the owner result without a privileged detail
read. The shared SQL receipt is keyed by tenant, actor, target and operation;
the payload hash includes the source revision and preserves Keep/Set/Clear.

The owner checks current Update/Own authority, admits the receipt, locks its
lease before the aggregate (and tag attachment writer where needed), then
commits owner writes, events and completion together. The ordinary edit
acknowledgement stores the original revision and whether the schedule changed.
Successful replay is independent of the current revision, does not rewrite
rows or repeat events, and rechecks Publish authority if the original command
changed a schedule. Empty patches preserve the revision. A different payload
under the same command ID is a conflict, not a durable rejection of the original.
A genuinely stale new command returns a durable `BlogError::EditRejected` after
rollback; GraphQL marks it as `extensions.outcome = "rejected"`, and native admin
returns the corresponding typed rejection. REST retains its ordinary error
envelope: retain the command ID and exact patch when the outcome is uncertain.
Unknown infrastructure/authorization outcomes must not authorize a fresh key.
The existing AI operation namespace and scalar revision receipt are unchanged.

Both browser adapters journal edits by tenant, actor and post before dispatch.
Recovery in the same tab resends the original patch including the original
revision, never a new diff of the freshly loaded snapshot. Fields are blocked
while the retained edit is unresolved. Durable rejection permits a new
command only after matching cleanup; success consumes the predecessor before
reload/navigation. A lost tab or cleared storage loses local recovery; server
replay remains subject to the shared receipt retention policy. Mounted and
PostgreSQL execution evidence for this cutover remains pending.

Replay validates the stored outcome as well as its JSON shape. Invalid success
identities, unsupported rejection statuses or empty rejection codes/messages
are invariant failures, never authoritative acknowledgements or rejections.

Both admin editors persist the original key and payload before dispatch. On
reload or remount they restore the pending request from the same tab for the
authenticated actor and tenant and wait for an explicit retry. The native
request includes the expected scope, checked against authentication before
the owner call. GraphQL uses the captured credential and tenant confirmation.
The record carries no credentials. Logout detaches the editor from its record.
Returning to the same scope in the tab can recover it. Storage failure blocks
creation, and clearing tab data or closing the tab can lose the request.
Durable rejection permits correction with a fresh key after matching cleanup.
Success consumes submit ability before independent detail reload/navigation.
Mounted verification remains tracked in the implementation plan.
AI and Starter entrypoints allocate identities for new owner
calls; cross-invocation retry guarantees require their caller to retain identity.

## Page Builder widget contract

Blog owns the schema, normalization and read-only preview of three Fly widgets.
The module manifest owns widget/contribution identities; `BlogWidgetService`
owns their behavior. The editor persists configuration under `props`, never
copied Blog records. All transports independently require an authenticated
principal bound to the current tenant, the enabled Blog module, and
`blog_posts:read`. Category preview additionally uses the canonical Category
Read/List authority. Post preview retains PostService's editorial/public/Own
scope and channel policy rather than elevating the caller.

Each `schema_id` equals its `widget_type`; owner format discriminators and catalog
payloads have one current shape without independent version selectors. Module
semver owns evolution. A new post-detail block has no invented record ID and is
reported incomplete until the author selects an existing post; the two list
blocks have valid empty/default props.

| Widget | Props | Preview |
| --- | --- | --- |
| `blog.post_list` | Optional `category_id`, `after`, `locale`; `per_page` defaults to 12 and is bounded to 1..100 | Deterministic owner post page with `next_cursor`, resolved locale and existing read policy. The cursor is bound to the default owner sort. |
| `blog.post_detail` | Required non-nil `post_id`; optional `locale` | One owner post, including requested/effective/available locale provenance and canonical richtext projection. |
| `blog.category_list` | `page` defaults to 1 and is bounded to 1..100000; `per_page` defaults to 20 and is bounded to 1..100; optional `locale` | A deterministic owner Category page with canonical Taxonomy projection. |

Props must be an object. Unknown fields, including tenant/user/channel identity,
are rejected. Explicit JSON null is rejected; optional empty UI strings are
omitted so cleared optional controls have one canonical representation. UUIDs,
cursors and content
locales use the canonical owner validators. All schemas explicitly forbid
additional properties and use flat string/integer fields supported by Fly's
live property editor. Caller-supplied schema references must exactly match the
registered contribution, and are never fetched as URLs.

`GET /api/blog/widgets/catalog`, `POST /api/blog/widgets/validate` and
`POST /api/blog/widgets/preview` expose this contract; invalid props return a
structured validation result and HTTP 422, without executing a data query.
GraphQL exposes the same catalog/validation/preview through `blogWidgetCatalog`,
`validateBlogWidget` and `previewBlogWidget`. Native admin server functions and
the GraphQL facade call these same owner operations. Preview never mutates
Blog state, revisions, events or the Fly draft. Only owner-validated normalized
props are subsequently applied by the Page Builder through its ordinary Fly
commands. Missing runtime and infrastructure errors use `BlogPublicError`.

## Category owner contract

Category update prepares its canonical response in the same transaction as
localized copy, settings, revision, and the reindex event. A projection failure
rolls back those effects. An unchanged update returns the current projection
without rewriting state or publishing an event.

Blog Category localized names are bounded by the canonical Taxonomy Category owner contract: a name is at most 120 characters. The Blog DTO/OpenAPI schema and service validation use the same bound, so invalid names fail as Blog input validation before any Taxonomy mutation is attempted.

Category route normalization is also delegated to the canonical Taxonomy normalization primitive. Blog Category settings are extension state rather than a second domain model: they must be JSON objects and are bounded to 64 KiB when encoded. The owner service validates this contract on writes and reads, and the canonical Blog schema migration (`m20261029_000001_create_blog_schema`) adds a database backstop that rejects non-object or oversized persisted JSON on PostgreSQL and SQLite. This keeps transliteration and routable Unicode handling identical between Blog's command boundary and Taxonomy's persisted route keys. The normalized route key is also bounded to Taxonomy's 120-character storage contract before the canonical mutation, so an oversized slug cannot fall through to a persistence-layer failure.

## Tag owner contract

Canonical tag identity now lives in shared `rustok-taxonomy` (scope-aware terms
with localized copies); Blog keeps `blog_post_tags` as the module-owned relation table
for post attachments.

Blog Tag localized names and caller-supplied slugs are bounded to 100 Unicode
characters. The Blog Create/Update DTO schemas and service validation use the
same character-count semantics as the canonical Taxonomy term validator; UTF-8
byte length is not used for these user-facing limits. Post tag mutations enforce
the same 100-character bound for Blog-owned module:blog terms after Taxonomy
resolves or creates them, while shared global Taxonomy tags remain attachable
without inheriting Blog's local length policy. Taxonomy invalidates tenant Search
in the same transaction when a shared global Tag is updated or deleted, including
exact-locale Translation-target applies.

When no Taxonomy provider is attached, the fallback reads tag labels only from
Blog-owned `blog_tag_usage` rows. Such snapshots have `scope_type=unavailable`
and are display-only; they cannot authorize Tag mutations. Tag creation, update,
deletion, and attachment fail with `TAXONOMY_PROVIDER_UNAVAILABLE` (HTTP 503).
Blog never reads or writes `taxonomy_terms` directly, and a missing provider
must not be treated as a successful no-op write.
Category reads without a provider are empty/not-found rather than invariant
failures. Category hierarchy mutations also fail with the same 503 until the
canonical Taxonomy provider is attached.
Category deletion has a second required capability: the host-owned
`BlogCategoryDeleteCleanupPort`. If it is missing or a Noop implementation is
attached, deletion returns `BLOG_CATEGORY_CLEANUP_UNAVAILABLE` (HTTP 503) and
leaves the canonical Category untouched.

## Post input length semantics

The Blog Post DTO length contracts use Unicode character counts for title,
excerpt, SEO title, SEO description, and archive reason. The owner service uses
the same character-count semantics. ASCII-normalized slug and channel-slug
limits are byte-bounded by their storage/route contracts.

## Post owner contract

### Create

`CreatePostInput` requires an explicit content locale and canonical
`RichTextDocument`. The supplied locale is normalized before storage.

The Blog slug is canonical/global for the post, not per locale.

Arbitrary `metadata` is extensibility data only. The owner rejects metadata keys
that shadow canonical typed state, including tags, category, featured image, SEO,
and channel visibility.

### Update

`UpdatePostInput` has these semantics:

```rust
pub struct UpdatePostInput {
    pub locale: Option<String>,
    pub title: Option<String>,
    pub content: Option<RichTextDocument>,
    pub excerpt: Patch<String>,
    pub slug: Option<String>,
    pub tags: Option<Vec<String>>,
    pub category_id: Patch<Uuid>,
    pub featured_image_url: Patch<String>,
    pub seo_title: Patch<String>,
    pub seo_description: Patch<String>,
    pub channel_slugs: Option<Vec<String>>,
    pub metadata: Option<Value>,
    pub version: i32,
}
```

`Patch<T>` means:

- `Keep`: field omitted, preserve current value;
- `Set(value)`: store the supplied value;
- `Clear`: explicitly store NULL/remove the optional value.

The predecessor `version` is mandatory. Update is compare-and-swap bound to
that version and conflicts fail closed.

A localized mutation requires an explicit locale. Runtime fallback locales are
read policy and are never used as write provenance. Creating a previously absent
locale requires that locale's own required `title` and `content`; Blog never
copies text from another locale and relabels it.

### Lifecycle

The allowed transition graph is:

```text
Draft     -> Published
Published -> Draft
Published -> Archived
Archived  -> Draft     (restore)
```

Production commands consult the same domain transition table:

- `publish_post`
- `unpublish_post`
- `archive_post`
- `restore_post`

Invalid transitions fail; transports/UI do not reinterpret them. Each transition write
is conditional on the exact tenant, author, source status and predecessor version.
The owner write primitive validates the transition edge and repeats the source-status
predicate in the SQL mutation, so a stale status snapshot cannot be overwritten even
if another writer failed to advance the version.

### Reads and lists

`PostResponse.version` is the edit predecessor revision.

Locale resolution on reads follows the shared runtime fallback contract, but an
existing post with no localized records is a storage invariant violation rather
than a fabricated empty post. Persisted Article richtext JSON is also an owner
storage invariant: malformed JSON or a document that no longer satisfies the
fixed Article profile fails closed as an internal Blog invariant, never as client
input validation.

`PostListQuery` is an owner list/filter API, not full-text search. Sort fields
and order are typed through `PostSortField` / `PostSortOrder`, and owner
queries use a stable post-id tie-breaker. The authenticated GraphQL list exposes
the same choice as `BlogPostSortField` / `BlogPostSortOrder` on `PostsFilter`;
its keyset cursor is bound to the sort it was issued for, so a cursor replayed
with another sort is rejected instead of resuming at a wrong position. Both
admin lists expose that choice as a control and drop the cursor when it changes.

The admin text filters `slug` and `title` are substring list filters, still not
full-text search: case-insensitive `LIKE` matches whose wildcard characters are
escaped literally, with trimmed needles capped at 255 characters (an oversized
needle is a validation error, never a silently dropped filter). `slug` matches
the post's own slug column; `title` matches the translation the projection
would display for the requested locale chain (requested, explicit fallback,
platform fallback, then the lexicographically smallest canonical stored locale).
The database selects that translation before matching and before keyset
pagination. PostgreSQL uses the `C` collation and SQLite uses binary ordering
for the final locale choice, matching the projection's Rust ordering.

Full-text search remains the Search capability's responsibility.

## Derived state and events

Blog lifecycle/content mutations publish typed Blog lifecycle/update or neutral
reindex events through the Events publisher selected by the host. Tag commands,
content promotion and demotion, Taxonomy translation, and Blog listeners use
the same publisher within their owner transactions. Blog's owner-operation
receipts remain in shared SQL storage for replay of post creation, ordinary edits and AI editorial updates.

Comments lifecycle events are invalidation signals; their payload status and
ULID ordering are not state authority. For each accepted `blog_post` event, the
projection:

- is tenant-scoped and idempotent through the Blog delivery ledger, where the
event id is an exact-delivery receipt key only;
- captures the post-owned `comment_projection_revision`, reads the authoritative approved
public total through `CommentsThreadPort` outside a Blog transaction, then locks
the tenant-scoped Blog post and retries the owner read if a newer projection
revision committed while the read was in flight;
- writes the absolute Comments-owned total into `comment_count` using checked
storage-range conversion; negative persisted counters and values above the Blog
storage range fail closed rather than wrapping or saturating;
- atomically commits the count update, delivery receipt and incremented
`comment_projection_revision`; it does **not** mutate Blog business `version` or
business `updated_at`;
- publishes neutral `ReindexRequested { target_type: "blog" }` only when the
absolute `comment_count` changes;
- includes the post-owned `comment_projection_revision` (serialized as `projection_revision`) in the public snapshot
identity. The bounded snapshot writer compares that revision before and after
the live Comments read and skips the write if the projection changed.

Pre-existing persisted `comment_count` values are repaired by the bounded,
tenant-scoped `blog reconcile-comment-counts` CLI command. The command uses the
Comments owner port, a resumable post-ID cursor and the per-post projection
revision fence shared with event projection. Each successful non-dry-run
owner read advances the same post generation even when the count is unchanged;
dry-run only compares a stable read. It does not create synthetic delivery
receipts or mutate the post business revision. Its machine-readable result includes each changed
post's previous and authoritative counts. Run it for every tenant. PostgreSQL
concurrency, replay, retention and rollback execution evidence remains pending.

- public comment creation performs the public post/channel boundary twice: before
  the external Comments create and again after it; if publication, channel
  visibility, channel activity/module binding, or terminal deletion changes during
  the race, the created comment is compensated with a fresh idempotent delete
  command before the caller receives success.

## Tenant authority

`TenantContext` is authoritative in GraphQL/HTTP/native host adapters. Optional
GraphQL tenant arguments may only match the current tenant; they cannot switch
tenants. Authenticated actor tenant mismatch fails closed on both queries and
mutations.

Privileged Blog post reads use the same owner permission resource as Blog writes:
`Resource::BlogPosts`. The generic platform `Resource::Posts` permission is not a
fallback authority for Blog drafts or archived posts.

## Public error contract

Internal services return `BlogError`. Public HTTP/GraphQL/native boundaries map
through the owner-controlled `BlogPublicError` descriptor.

Database/connector/internal details are redacted. Typed not-found, conflict,
forbidden, validation and business errors retain their public status/code
semantics.

Persisted enum decoding, missing/duplicate canonical Taxonomy Category projections,
unsupported storage backends and broken host composition are internal failures, not
client validation. Taxonomy dependency errors preserve not-found/conflict/internal
classification when crossing back into Blog. Native server functions never render
raw owner/dependency errors and resolve host runtime context fallibly.

## Integration boundary

`src/integrations/` adapts Blog owner state to external capabilities (SEO,
Reactions, public-comment snapshots). Integration adapters must use owner
services/helpers/ports and must not become a second repository or business-policy
implementation.

SEO distinguishes true owner not-found from infrastructure failure. Reaction
authorization consumes the Blog owner subject snapshot rather than querying
Blog entities directly.

## Comments / FBA

Blog consumes Comments through `CommentsThreadPort` and typed `PortContext` /
`PortError`.

`CreateCommentInput.command_id` is the stable logical command identity and must
be reused by callers across retries so provider idempotency remains stable.

Request-path CommentService calls use the tenant's `comments_port_timeout_ms`
budget (default 2 seconds, capped at 60 seconds); the event projection uses a
fixed 2-second budget. Blog enforces both at the consumer boundary because
`PortContext.deadline_ms` is metadata and does not guarantee cancellation by
an in-process provider. A caller-side timeout returns HTTP 504
(`COMMENTS_PROVIDER_TIMEOUT`). A timed-out write may already have committed
in Comments, so clients must retry with the original command identity rather
than allocating a new one.

Comment reads and mutations that start from a Comments record revalidate the canonical Blog post in the same Blog service boundary. A stale Comments thread left briefly by asynchronous target-deletion processing is therefore not treated as a valid Blog surface.
Comment creation also revalidates the canonical post after the external Comments write; if terminal deletion won the race, Blog compensates the created comment with a fresh idempotent delete command and returns post-not-found. The terminal `TargetDeleted` event remains the durable cleanup backstop.

Current Blog FBA status is `boundary_ready`, not `transport_verified`.
Remote transport and runtime fallback/live evidence remain separate promotion
requirements.

## Module-owned UI contract

`admin/` and `storefront/` are owner-local adapter crates. They do not own
Blog domain policy.

The admin edit model carries `PostResponse.version` and a retained command ID;
edit transports require both before sending an update. Lifecycle UI exposes explicit restore for archived
posts.

The admin category workspace (child page `categories`) manages Taxonomy-owned
categories through the Blog owner contract on both transports: the list pages
the owner projection in the admin locale, create sends the parent and the
canonical sibling position, update sends only localized copy (name, slug,
description) where the description uses Patch semantics so an emptied field
clears while an untouched one is not re-sent, and delete requires the host-
composed `TaxonomyCategoryDeleteCleanupPort` (the owner fails closed without
it). Moving a category in the hierarchy or changing the sibling position stays
an owner command, mirroring the Next admin surface.

The manifest's bundled UI locales (currently `en` and `ru`) describe shipped
interface translations only. They do not restrict tenant Blog content locales.

The storefront package also exposes an authenticated Blog-bound public comment
composer. Its native and GraphQL write adapters preserve the current tenant,
require `comments:create`, require an enabled Blog channel, and delegate the
write through `CommentService::create_public_comment` and the Comments owner
port. The `hide_comment_form` degraded mode is source-verified: unavailable and
timeout states preserve the article and explicit availability message while
hiding the composer. Both storefront transports also suppress cached comment
items (`cachedSnapshot=false`, empty `items`, and `total=0`) when Comments is
unavailable or times out. Snapshot cache reads and writes are best-effort and
capped at 250ms so a slow cache cannot extend the public Comments response.
Runtime/browser execution remains pending.

## Verification

Canonical reference gates:

```bash
npm run verify:module-source-layout
npm run verify:module-reference-contract
npm run verify:blog:fba
cargo xtask module validate blog
cargo check -p rustok-blog
cargo test -p rustok-blog --lib
cargo test -p rustok-blog --test post_creation
cargo test -p rustok-blog-admin --lib --features ssr
```

Creation transport tests exercise REST and GraphQL; the admin SSR tests exercise
the native HTTP dispatcher. PostgreSQL replay, contention and injected Outbox
rollback scenarios are opt-in. Set `RUSTOK_BLOG_TEST_DATABASE_URL` explicitly to
a test PostgreSQL instance whose account can create/drop disposable databases,
then run:

```bash
cargo test -p rustok-blog --test post_creation --test post_creation_postgres -- --ignored
```

These tests use isolated databases and remove them after the scenario. An
ordinary test run leaves PostgreSQL scenarios ignored; it does not certify
their behavior.

The FBA registry is `crates/modules/rustok-blog/contracts/blog-fba-registry.json`.
The Comments projection contract is
`crates/modules/rustok-blog/contracts/evidence/blog-comments-event-projection.json`.

## Minimum Contract Set

### Input DTOs/Commands
- Input contract is defined by the public DTOs/commands from the crate.
- All changes to public DTO fields are considered breaking changes and require synchronized updates to transport adapters in `apps/server`.

### Domain Invariants
- Module invariants are enforced in services/state machines and DTO validation; invalid transitions/parameters must result in a domain error.
- Multi-tenant boundary invariants (tenant/resource isolation, auth context) are considered a mandatory part of the contract.

### Events / Outbox Side Effects
- If the module publishes domain events, publication must go through the transactional Events contract without local workarounds.
- Event payload and event-type format must remain backward-compatible for cross-module consumers.

### Errors / Failure Codes
- Public `*Error`/`*Result` types of the module define the failure contract and must not lose semantics when mapped to HTTP/GraphQL/CLI.
- For validation/auth/conflict/not-found scenarios, a stable error-class must be maintained, used by tests and adapters.

## Channel availability

`BlogChannelAvailability` binds the Channel owner's published availability port
to a Blog service or a host-resolved request. The host supplies the same
provider to GraphQL, HTTP, native storefront and Search. The availability
decision is tenant-bound and provider failures remain errors.
`BlogChannelRuntime` also accepts the Channel owner's existing embedded write
reference participant. Post creation and visibility replacement validate and pin
each normalized tenant-owned reference in the caller's transaction; an inactive
Channel remains valid for editorial visibility. Missing providers reject scoped
reads or writes, while globally visible posts do not require a Channel provider.
The Blog server build does not link the Channel runtime; the host supplies both
participants. The write participant remains co-located, not a remote transaction.

### Concurrent moderation owner boundary

Blog delegates moderation to Comments. The Comments port fences its active owner-operation lease before writes and checks moderation authority before replay. A failed rollback does not finalize the receipt. Moderation and deletion follow thread-before-comment locking; identical status transitions do not advance the owner revision. Blog's count remains an absolute derived projection, not a counter updated from a moderation response. The PostgreSQL race regression is source-only pending maintainer execution.

Both administrative clients retain the moderation command UUID, target, decision
and requested locale in actor/tenant/post-scoped tab session storage. Explicit
retry does not depend on queue membership. Positive acknowledgement clears the
exact retained predecessor. Blog moderation forwards the actual authenticated
actor and effective permissions to Comments. The signed TCP delegation binds
the user, tenant, operation and complete request; the owner rechecks permissions
and binds the receipt and status event to that actor. Typed durable rejection
is now emitted only when Comments confirms the exact failed moderation receipt;
GraphQL uses the existing rejection extension and native has a typed outcome.
Both clients release the retained command on this proof, not on arbitrary
nonretryable errors. Failed target preflight permits only read-only recovery
through the Comments owner, with the exact request and current authority.
New delete receipts preserve target identity, and legacy null receipts need
surviving tombstone evidence. Moderation, update and reviewed deletion require
an exact positive owner revision. REST PUT accepts `expected_revision` in the
body; DELETE requires it alongside `command_id` in the query. Comment detail
returns the owner revision as an exact decimal string (nullable only for legacy
receipt responses). A stale precondition returns HTTP 409 without a mutation.
The existing storefront clients still mount creation only; this change does
not add edit/delete GraphQL or native mutation surfaces.
Receipts created under the former system actor are not transferable to a user.

`BlogEditorialDraftPort` in [the Blog contracts package](ports/README.md#editorial-drafts) publishes editorial prepare and save operations. The Blog implementation owns draft authorization, plain-text conversion, command identity and revision fencing.
