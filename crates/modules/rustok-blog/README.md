# rustok-blog

Blog uses the [platform storage binding](docs/README.md#storage-binding)
for posts, categories, tags, redirects, preview tokens and projections. The
host selects the store. Blog owns publication rules and channel visibility.

## Storefront section homepage

Set the Blog module's optional `storefront_home_page_id` to the UUID of a
published Page Builder page. The optional content mounts only on the Blog
overview, not on posts, searches or paginated/filter views. This field
requires both Blog and Pages and does not change the website homepage.

## Purpose

`rustok-blog` owns the Blog domain: posts, Blog Category membership/settings,
Blog-owned post-term relations, and comment integration through the neutral
`rustok-comments-ports` contract implemented by `rustok-comments`.
Shared vocabulary and canonical Blog Category localized identity are provided by
`rustok-taxonomy` through explicit owner boundaries.

## Canonical native module reference layout

`rustok-blog` is the first enrolled reference implementation for the canonical
native module source layout defined by
[`docs/backend/module-backend-implementation.md`](../../../docs/backend/module-backend-implementation.md)
and the canonical layout ADR.

The physical source tree separates module wiring, domain policy, application
services, persistence, integrations, and transports without changing the public
Blog contract:

- `src/module.rs` owns `RusToKModule` / `MigrationSource` wiring;
- `src/domain/` owns the Blog state machine and article richtext policy;
- `src/services/` owns application/use-case orchestration and the `runtime`-gated
  module-work registrations (`src/services/scheduler.rs`);
- `src/entities/` and `src/migrations/` own Blog persistence;
- `src/integrations/` owns SEO, reaction, public-comment snapshot, and
  route/target-deletion adapters;
- `src/graphql/` and `src/controllers/` are thin owner transport adapters;
- `src/lib.rs` is a facade that preserves deliberate public re-exports.

The [operational CLI package](cli/README.md) keeps its public factory, command
adapters and runtime binding in separate source files under `cli/`.

Large responsibilities are nested below their owner slot. In particular,
`PostService` is split into command, query, repository/projection, helper-policy,
and test files instead of one shared source hotspot.
Public lists and editorial/feed reads live in `src/services/post/queries/public_feed.rs`.
Manual and scheduled publication share the guarded transaction write in
`src/services/post/commands/transition.rs`. GraphQL request and post visibility
policy lives in `src/graphql/query/visibility.rs`; the GraphQL root still owns
its resolver signatures and schema.
The preview-token HTTP lifecycle lives in `src/controllers/preview_token.rs`.
Shared HTTP authorization lives in `src/controllers/authorization.rs` and
the router and OpenAPI document both reference the capability handlers directly.

The baseline Blog migration keeps the **single registered**
`m20261029_000001_create_blog_schema` identity. Its responsibilities are
split below `src/migrations/m20261029_000001_create_blog_schema/schema/`:
ordered table builders, PostgreSQL constraints and SQLite triggers. No
new migration identity or upgrade/compatibility path is introduced. Tag
attachments (`blog_post_tags`) and their usage projection
(`blog_tag_usage`) declare composite `(tenant_id, tag_id)` foreign keys to
`taxonomy_terms(tenant_id, id)` with `ON DELETE CASCADE` in their shared
table builders, so term deletion enforces the same tenant-scoped cleanup on
PostgreSQL and SQLite.

The source shape is guarded by `npm run verify:module-source-layout`. That profile
admits only `lib.rs` and `module.rs` at the source root, so Blog has no root
`runtime.rs`: a runtime handle bundle belongs in `src/module.rs` or an existing
responsibility slot, which is why the `runtime`-gated
module-work registrations live in `src/services/scheduler.rs`.

## Canonical reference semantic contract

Blog is not a reference merely because its folders are canonical. It is also the
first implementation of the semantic reference contract in
[`DECISIONS/2026-09-18-canonical-native-module-reference-contract.md`](../../../DECISIONS/2026-09-18-canonical-native-module-reference-contract.md).

Key invariants include current-tenant authority, truthful locale provenance,
explicit `Patch<T>` updates, mandatory edit CAS, one executable lifecycle
policy, derived-state/business-revision separation, redacted public errors,
private persistence entities (with zero leakage; the orchestration bridge executes
via typed in-transaction owner commands in `services::orchestration` re-exported by
`ports`, closing finding L-4), owner-service integration seams, deterministic pagination,
and honest FBA readiness.

Blog publishes through the host-selected Events transport. Post creation uses
a caller-retained `command_id` and the shared SQL owner-operation receipt. Data, events and completion commit together; replay returns the original
UUID under current authority. Both editors persist the original request before
dispatch and restore it after reload in the same tab and authenticated scope.
The operator explicitly retries that request. Ordinary editing likewise requires
a caller-retained command ID and source revision. REST, GraphQL and native
admin use the same owner receipt lifecycle; both editors retain the exact patch
in a tenant/actor/post-scoped tab journal. A successful replay does not mutate
the post or append another event. Schedule-changing receipts recheck Publish
authority on replay. The [edit contract](CRATE_API.md#replayable-post-editing)
describes the distinction between a durable rejection and an unknown outcome.
Execution evidence for the ordinary edit cutover is pending. The creation contract describes
storage and transport outcomes. [Replayable post creation](CRATE_API.md#replayable-post-creation)
Executed PostgreSQL scenarios cover concurrent retries, durable GraphQL outcomes,
service/pool reconstruction and atomic Outbox failure/retry; the
[reference evidence](docs/implementation-plan.md#post-creation-replay-continuation-2026-11-06)
records commands and their limits.

The module-owned UI packages use a separate adapter profile:
`core/` for commands/presentation/tests, `transport/` for GraphQL/native
adapters, and `ui/` for render/controller components. Bundled UI locales are
interface-copy coverage and do not restrict Blog content locales.

Run both `npm run verify:module-source-layout` and
`npm run verify:module-reference-contract` before using Blog as a template.
The [annotated connection map](docs/README.md#reading-and-extending-the-reference)
identifies actual permission, transaction, event, Search, cache, provider and UI
seams, including the limits of the current Media example.

## Responsibilities

- Provide `BlogModule` metadata for the runtime registry.
- Own Blog post lifecycle, Blog Category membership/settings/revision, SEO, and
  Blog-local orchestration.
- Own Blog GraphQL and REST transport adapters alongside domain services,
  including comment moderation and category CRUD under `/api/blog/categories`.
- Keep REST handlers on narrow `BlogHttpRuntime` state; the manifest-declared
  Axum router builds it from `HostRuntimeContext` and the host transactional
  event bus.
- Publish module-owned Leptos admin/storefront packages for installable UI
  surfaces.
- On both Next and Leptos storefronts, a nonempty `?q=` selects the Search
  owner's published Blog corpus rather than substring-filtering a Blog feed
  page. `category` UUID and exact localized/canonical `tag` are applied in
  Search SQL before its nine-result relevance/offset pagination; `?page=` is
  consistent across frameworks. With no query, Blog retains its own
  pinned-post keyset cursor. The indexed Blog document is an eventual read
  model and the live Blog Search audience port rechecks publication/channel.
- Keep Blog configuration limited to settings that have a canonical runtime owner;
  unused manifest-only settings are not declared.
- Publish separate typed RBAC resources: `blog_posts:*`,
  `blog_categories:*`, and the Blog-owned `tags:*` permission surface.
- Keep Blog Category commands synchronized with canonical Taxonomy Category
  state without restoring retired Blog Category translation storage.

## Category Taxonomy boundary

The former Blog-owned Category Translation target has been retired.
`BlogCategoryTranslationTargetProvider`, its owner change journal, its live
translation mirror and its provider-era test/evidence sources are not production
entry points.

The current boundary is:

- `rustok-taxonomy` owns canonical Blog Category localized copy and route
  history;
- Blog Category reads and mutation responses project canonical Taxonomy state;
- a `BlogTaxonomyPort` snapshot states the locale it was asked for and the locale
  of the copy it returned; Blog rejects a Category or tag snapshot that omits
  them as a broken projection and does not substitute a locale. A tag update
  checks this inside its transaction, so the update rolls back;
- Blog Category create/update and hierarchy commands synchronize Taxonomy in the
  owner transaction;
- Blog Category delete delegates canonical lifecycle cleanup to Taxonomy;
- `blog_categories` remains Blog-owned for module membership, settings, owner
  revision and local command invariants;
- historical migration `000020` may read the donor translation table through a
  migration-local entity during upgrade, after which `000021` irreversibly removes
  `blog_category_translations` and `blog_translation_changes` once same-ID
  Taxonomy ownership is proven.

The embedded server registers the `rustok-content-orchestration` implementation
of `BlogTaxonomyPort` and the Flex cleanup callback. REST, GraphQL, Search,
Leptos, widget previews and RSS use the same provider. Its Category scope is
`module:blog` and its canonical Category key is `blog-category-{category_id}`.
The integration fixtures attach the embedded adapter and exercise the same
owner port. Blog retains Taxonomy and orchestration as development dependencies
for these fixtures.

The embedded Translation integration uses the shared `taxonomy/term` target
for Blog Categories and Tags. It checks that Blog is enabled for the tenant
and requires the same Blog resource grants and field limits as the editor.
An applied Category translation advances the Blog membership revision.
Taxonomy copy, journal evidence, Blog revision and the Blog Search reindex
event commit together. Tags expose name and slug and reuse the normal tag
alias history when a localized slug changes.

Custom hosts that omit the port still get `NoopBlogTaxonomyPort`. Category
list reads return an empty result; tag reads use only Blog-owned usage
projections and expose fallback labels as display-only. Category and Tag
create/update/delete/move/reorder/attach operations fail with
`TAXONOMY_PROVIDER_UNAVAILABLE` (503) until a real provider is attached.
Category deletion additionally requires a real cleanup port; a missing cleanup
capability returns `BLOG_CATEGORY_CLEANUP_UNAVAILABLE` (503). A standalone Blog
with a working Category and Tag lifecycle still needs a real provider and a
separate storage cutover for its tag foreign keys.

Do not reintroduce a second `blog/category` Translation provider or direct
localized Blog Category storage. Translation-control-plane work for Category
copy must use the canonical Taxonomy owner contract.

## Interactions

- Uses the selected `rustok-channel-ports` providers for public read gating and
  co-located transactional visibility reference validation. Unscoped operations
  need neither provider; scoped operations fail closed if the required provider
  is unavailable. Channel's runtime is composed by the host, not Blog.
- Uses the Content-owned `rustok-content-richtext` portable policy and
  `rustok-api::locale` without a Content runtime dependency; cross-domain
  orchestration is composed outside Blog. The existing host profile still
  selects Content for those cross-owner flows.
- Treat `rustok-comments` as an optional capability provider. Blog publication,
  category, tag, and post serving do not depend on Comments being enabled.
- Blog comment writes consume `RichTextDocument`; moderation reads consume the
  Comments-owned `RichTextView` and plain-text projection.
- Blog article writes accept the shared `RichTextDocument`; the owner applies
  the fixed `article` profile and persists canonical root JSON.
- Routes comment reads, create/update/delete, and moderation through the neutral
  `CommentsThreadPort` contract from `rustok-comments-ports`; Blog does not import
  or call `CommentsService` directly.
- A generic `comments:create` grant never permits comments on drafts, archived
  or channel-hidden posts or bypasses the Blog comments mode: public REST and
  GraphQL writes apply the Blog publication/channel/policy gate. The separate
  owner create command requires `comments:moderate`, and both flows recheck
  the target after the external owner write; if it disappeared, they issue an
  idempotent compensating delete.
- A generic `comments:list` grant serves only Comments' approved public
  projection after rechecking Blog mode and channel visibility; the full
  pending/spam/trash queue requires `comments:moderate`. Direct comment
  details are available to a moderator or to the comment's own author;
  other readers see only approved comments on currently public posts.
- The static `blog -> comments` lifecycle edge is removed. Blog owns comment-surface
  policy; Comments owns threads, bodies, moderation, and retention. Provider absence
  fails comment operations closed while Blog publication serving remains available.
  Public comment reads revalidate post/channel visibility and the current Blog
  discussion mode after the Comments owner response. Cached approved-comment
  snapshots are never returned after the discussion becomes disabled, even if
  the mode changes during an upstream timeout.
- Concurrent moderation and deletion serialize at the Comments owner. Its port locks the live receipt before writes and retains uncertain rollback outcomes for recovery. Blog does not use a mutation response as counter authority.
- The projected `comment_count` on a post counts **approved comments only** — the
  number a public reader can actually see. Creation is moderation-pending and does
  not move the counter; approval moves it exactly once; moving a comment to
  spam/trash or deleting it moves it back; body edits never change it. The
  moderation queue reports its own totals separately and is not this counter.
- Reactions remains an optional integration. Blog owns whether its post surface
  requests reactions; the Reactions owner controls reaction capabilities and state,
  and effective availability must be resolved through an owner contract rather than
  by reading another module's lifecycle row.
- Profiles is optional presentation enrichment. Blog consumes the neutral
  `rustok-profiles-ports` reader contract through host-composed GraphQL runtime data.
  When the provider is not composed or becomes unavailable, Blog returns posts with
  `author_profile = null` and never queries Profiles-owned tables directly.
- Depends on `rustok-taxonomy` for the shared tag dictionary and canonical Blog
  Category copy/hierarchy projection while keeping `blog_post_tags` Blog-owned.
  Global Taxonomy tags may be reused by Blog reads and attachments, but Blog tag
  mutation commands are restricted to `module:blog` terms; shared vocabulary remains
  Taxonomy-owned.
- Blog-owned `blog_tag_usage` is a synchronous derived read projection of
  `blog_post_tags`. It keeps tag-list pagination database-bounded, preserves
  `use_count DESC, canonical_key ASC, tag_id ASC` ordering, keeps zero-use
  module-local tags visible, and removes zero-use global tags. Taxonomy remains
  canonical for term identity and `canonical_key`; the projection is never an
  independent write source.
- PostgreSQL tag mutations, tagged-post writes and content conversions take
  one Blog-owned transaction lock per tenant before changing posts or tags.
  The lock covers relation changes and the usage recount. SQLite serializes
  those relation writes through its database writer.
- Depends on `rustok-core` for module contracts, permissions, and
  `SecurityContext`.
- Depends on `rustok-api` for storage binding, authentication and shared
  GraphQL and HTTP request contracts.
- Used by `apps/server` through generated GraphQL composition and a
  manifest-declared Axum router mount.
- Used by `apps/admin` and `apps/storefront` through manifest-driven Leptos
  package composition.
- Search projection is a separate, asynchronously updated read model:
  `BlogSearchProjectionSource` emits only published, timestamped post
  translations with title, full article body, tags, category, author and
  `facets.category_id`; Search owns storage and PostgreSQL ranking. The host
  declares Blog as a **gated** Search audience. Blog authorizes each bounded
  candidate batch against the current tenant, post status, post-channel
  allowlist and Channel's active Blog-module binding rather than trusting the
  potentially stale search payload. Channel/tenant module disable and
  publication changes therefore hide results before the index catches up.
  Publication and channel membership are checked together in SQL. Search
  projection pages bound localized documents (not just post rows), resume
  within multilingual posts, and reject mixed-revision builds so a failed
  refresh is not mistaken for an empty replacement. SEO public target loads
  use the same public Blog read authority as slug resolution; authoring
  retains its separate system-authorized path. Bounded route reconciliation
  limits the SQL read itself and reports purge events only for bindings that
  were actually removed, without deleting a concurrently reassigned target.
  The final source read checks both the editorial revision and the projected
  comment-count value. Comment reconciliation does not advance the editorial
  revision; a changed count must therefore independently invalidate a stale
  Search document, while an unchanged-count receipt does not.
- Public Blog reads verify active Channel identities and typed post visibility
  allowlists. **Authentication alone does not bypass** that gate: only a
  tenant-wide editor may read posts independently of storefront channels.
  GraphQL and the native storefront call the embedded
  [published read port](ports/README.md) for public slug reads. It uses
  `PostService::get_post_by_slug_on_channel` to admit the post before loading
  its localized response. SEO and editorial reads share the owner service.
  REST and GraphQL authenticated post lists apply public channel filtering in
  the owner query before cursor/limit calculation for readers without editor
  authority; direct unscoped public reads see globally visible posts only.
  An effective `blog_posts:manage` grant is explicit editorial authority even
  when a narrowly scoped token has no unrelated grants used to infer a staff
  role. Public detail and list reads recheck the selected post revisions and
  channel admission after loading dependent data. A concurrently changed or
  withdrawn revision is not returned; a list cursor still advances over its
  original bounded window.
- Post adapters validate `blog_posts:*`; category adapters validate only
  `blog_categories:*`. Catalog `categories:*` and `blog_posts:*` do not
  authorize Blog Category operations.
- Blog services re-validate RBAC locally.
- Storage identity is immutable: the tenant and UUID of a post/category, a
  translation's parent post and a preview credential's identity/binding cannot
  be reassigned with SQL UPDATE. PostgreSQL uses owner-table triggers in
  addition to its composite foreign keys; SQLite also rejects identity-changing
  REPLACE operations on those identities. The migration
  `m20261204_000001_guard_blog_storage_identity` checks existing SQLite
  tenant links before installing guards and fails without guessing ownership
  if inconsistent rows already exist. Legitimate edits, lifecycle commands,
  revocation and deletion remain supported.
- `CategoryService::new(db, event_bus)` is the Category service constructor; the
  required `TransactionalEventBus` keeps owner mutation and Search reindex
  publication in the same transaction.

The [Distribution binding](../rustok-distribution/src/ai_blog.rs) uses Blog's
owner service for draft creation and unscheduled draft editing. Blog never
imports AI. Existing target posts and version fences are enforced by Blog;
publication and scheduling remain separate Blog commands.

## Publication and URL contract

- Post slugs are global canonical identifiers, not locale-aware. They are
  normalized through the shared Taxonomy route-key primitive, so non-ASCII titles
  are transliterated.
- Blog derives a post's canonical route from its slug through
  `canonical_post_route` (`/modules/blog?slug={slug}`). `BlogPostRouteOwner`
  owns retired-route redirects in `blog_post_routes`. Renaming a post keeps the
  previous route as a redirect. Public reads resolve it to the current post, and the
  storefront redirects permanently to the current slug. Creating a post may take
  a retired slug. Deleting a post purges its routes.
- Route cleanup does not depend on that delete path: Blog consumes `TargetDeleted` for
  `blog_post` targets (`blog_target_deletion_routes`) and removes the matching routes idempotently,
  reporting them through `UrlAliasPurged`. A route whose target is gone no longer resolves — the
  read returns "not found" and records the `dangling_route_redirect` module metric — and the
  `blog_route_reconciliation` module-work registration sweeps the remaining rows in bounded,
  tenant-scoped batches.
- Route event metadata uses `CANONICAL_POST_ROUTE_LOCALE` (the platform fallback
  locale). Blog slugs and persisted redirect sources are locale-neutral.
- `published_at` is the first publication time. It is preserved across
  unpublish, archive, and restore. `updated_at` tracks the last change.
- `featured_image_url` must be an absolute `http`/`https` URL or a root-relative
  path, at most 2048 characters.
- Public reads use the requested locale with the fallback chain
  `requested -> explicit fallback -> en -> lexicographically smallest available`
  (the final fallback is deterministic; it cannot depend on query order).
- Translations are stored one row per `(post, locale)` under a unique index.
  A locale is the platform-normalized, extension-free BCP-47 identity accepted
  by `TenantLocale` — up to 32 characters (`rustok_api::locale::MAX_LOCALE_TAG_LEN`).
  `m20261030_000001_widen_blog_translation_columns` aligned the PostgreSQL
  `locale`, `title` and `seo_description` column widths with that contract
  (512-char titles, 1000-char SEO descriptions); SQLite never enforced the old
  widths. Removing a single locale's translation is not part of the owner
  contract: a post keeps every locale it has been given, and adding a new
  locale requires both a title and content in that locale.

See [`DECISIONS/2026-10-08-blog-post-url-and-publication-contract.md`](../../../DECISIONS/2026-10-08-blog-post-url-and-publication-contract.md).

## Scheduled publishing

Scheduled mutation requires host `SharedScheduledPublishAdmission`. The server
locks the active tenant, serving composition and Modules lifecycle cursor in
that order on the same transaction as the post CAS and event append. Denial or
unavailable admission stops the pass before consuming the candidate. The
standalone CLI composes the same Modules owner fence through the selected
native distribution registry. A mismatched registry or unavailable package
metadata fails closed. Dry runs remain read-only; no simplified tenant-row
policy is substituted.

- Blog owns four durable work queues and publishes them to the host scheduler as
  `ModuleWorkRegistrations`; there is no module-local timer. The registration is
  `runtime`-gated in `src/module.rs`, the adapters live in `src/services/scheduler.rs`, and the
  host owns the poll loop and the deployment stop signal: `blog_scheduled_publish`,
  `blog_preview_token_cleanup`, `blog_route_reconciliation` and
  `blog_comment_projection_retention`. A deployment that does not
  run the host's module-work scheduler in `full`/`worker` mode gets no scheduled publishing.
- Every work item is tenant-scoped. The first discovery chooses the oldest due
  schedule; later claims rotate over due tenant ids, even if an earlier
  tenant has a permanently failing draft. The Blog-owned
  `blog_scheduled_publish_cursors` table persists one global rotation position
  and at most one continuation per tenant. A fresh equality token protects
  each compare-and-set, including deletion and recreation. This is a fairness
  hint, **not** a publication receipt or a lease; other host instances may
  claim the same tenant. The authoritative owner command scans
  due drafts and uses post-version CAS plus an exact scheduled timestamp
  predicate to reject concurrent edits, cancellations, and rescheduling.
- `PostService::publish_scheduled_posts(storage, limit)` attempts at most
  `limit.clamp(1, MAX_SCHEDULED_PUBLISH_BATCH)` = 200 due drafts per call,
  including failed attempts. The runtime worker resumes by `(scheduled_at, id)`
  on the next tenant pass and wraps when the remaining page is exhausted.
  The persisted continuation prevents a full page of failing drafts from
  hiding later healthy work across completed passes and process restarts.
  The worker saves it after the bounded pass, removes it on exhaustion, and
  prunes up to 200 idle tenant rows per discovery with both a fresh due
  predicate and the observed CAS token.
  A crash before checkpoint persistence can replay the page; the post CAS
  and transactional event append remain the only publication authority.
  A losing checkpoint CAS never overwrites the winner and is reported as
  retryable. No process-local tenant cursor map remains. Stop old scheduled
  workers before applying the forward cursor migration and start the updated
  workers afterward; standalone CLI cursor handling remains explicit.
  Each post runs the same versioned
  transition as manual publishing in its own transaction, with
  `BlogPostPublished` atomically announced under the system actor. The owner
  command is not reachable from an end-user transport. Its report distinguishes
  confirmed published IDs from unconfirmed attempts (including concurrent CAS
  conflicts and transaction/outbox errors). The worker reports Retryable when
  any attempt is unconfirmed; the CLI preserves committed IDs, reports the
  actual number of tenants processed, and returns a nonzero exit code for
  unconfirmed attempts. Its limit is a global attempt budget across tenants;
  a standalone caller may persist the returned `next_cursor` and resume using
  `--cursor`, including after partial failures. A null cursor ends a sweep;
  restarting without a cursor revisits failed drafts and newly due work. An unconfirmed attempt does not prove the post is
  still due: another transaction may already have resolved it. A fatal scan or
  transaction-admission error interrupts the pass and is retained as a typed
  error in the same report, without dropping IDs already committed. The CLI
  stops its cross-tenant pass on that interruption and includes it in its
  structured nonzero outcome.
- `scheduled_at` is a draft-only intent on both write paths. On create, setting it together
  with `publish: true` is rejected; on update, a `Set` patch is refused unless the row is a
  draft, and a past timestamp is refused on both. Publishing clears the schedule it consumed,
  so a published post never carries one.
- Scheduling, rescheduling and cancelling an existing schedule require the
  same owner-scoped publication permission as immediate publication, in
  addition to the respective create/update permission. Scheduling authority
  is checked before creation receipt replay and before acknowledgement of a
  schedule-changing edit receipt. Equal schedule intents are
  no-ops: they do not advance the revision or announce a new fact.
- Setting a schedule announces `BlogPostScheduled` in the same transaction (on create and on a
  `Set` patch); clearing it announces `BlogPostScheduleCancelled`. A `Keep` patch publishes
  neither event. A schedule-only update publishes no content event at all: the search corpus
  holds published posts only, so neither `BlogPostUpdated` nor a reindex request accompanies
  a pure scheduling change.
- `blog_preview_token_cleanup` deletes the expired preview tokens of one tenant, at most
  `bounded_cleanup_batch(limit)` rows per iteration (clamped into
  `1..=MAX_PREVIEW_TOKEN_CLEANUP_BATCH`, i.e. 500 — `0` means one row, never the whole backlog).
- `blog_route_reconciliation` removes at most 200 stale routes per iteration whose
  `blog_post` target no longer exists, and reports them through `UrlAliasPurged`. It is the
  safety net for a missed `TargetDeleted` delivery, so it complements the idempotent
  `blog_target_deletion_routes` handler rather than replacing it.
- `blog_comment_projection_retention` compacts the Comments projection delivery ledger
  (`blog_comment_projection_deliveries`): for each tenant/post it deletes deliveries
  that are at least 30 days old when a strictly newer per-post projection revision
  exists, at most 200 rows per tenant iteration. Discovery and batch selection
  preserve the highest revision for each post; they do not compare event IDs or
  retain a permanent frontier for every comment. A post with no newer delivery
  retains one generation row, and deleting a whole post still cascades its ledger
  rows away.

## Preview tokens

- `PreviewTokenService` mints an opaque 256-bit token (`URL_SAFE_NO_PAD` base64) for one post of
  one tenant. Only the token's SHA-256 digest is persisted; the plaintext is returned exactly
  once, by the create command, and token listings carry identity and expiry only. Tokens minted
  before the digest cutover no longer resolve and must be re-created. The REST read takes the
  token in the `x-blog-preview-token` header (never in the URL, which leaks into logs and
  browser history); the GraphQL `postByPreviewToken` argument is unchanged. A token read is
  unauthenticated by design: the token is the whole authorization of
  that read, which is why minting, expiry and revocation are strict. Brute-force protection
  is the 256 bits of entropy in the token (a guessing attempt resolves to "not found"), so
  the endpoint carries no per-token counter; deployments that want generic HTTP throttling
  place it at the host gateway, like every other public route.
- Minting is restricted to **drafts** and to the post author or a caller with post update
  permission. The TTL (`ttl_hours`, default 168) is validated against `1..=720`, so a token can
  neither be born expired nor outlive 30 days; an out-of-range request is refused instead of being
  stored.
- `get_post_by_token` resolves only an unexpired token whose tenant still has Blog enabled, and
  loads the post through the draft-only preview accessor. REST keeps its
  deliberately unscoped bearer-token contract. GraphQL uses
  `get_post_by_token_in_scope`, which additionally restricts the lookup to the
  current authenticated/request tenant, so a foreign tenant's token cannot
  leak its draft through a different tenant's GraphQL endpoint. A revoked,
  expired, foreign (in GraphQL), or module-disabled token reads as "not found".
  After assembling the draft response, the owner rechecks the exact credential,
  expiry and module admission before returning it, including when publication
  and subsequent unpublication occurred while the read was in flight.
- `revoke_token` locks the tenant-scoped parent post before checking current
  ownership and deleting the credential. A missing, foreign or concurrently
  removed token returns `PreviewTokenNotFound` (`PREVIEW_TOKEN_NOT_FOUND`),
  never a missing-post error or a successful zero-row deletion. The owner and
  REST creation DTOs omit bearer secrets from Debug diagnostics without changing
  the one-time serialized response.
- A token authorizes a read of a draft only, so leaving the draft state revokes the post's
  tokens inside the same lifecycle transaction: publishing (manually or through
  `blog_scheduled_publish`) and archiving both delete them. The accessor already refuses to
  serve a non-draft post, and revoking on the transition keeps a token row from coming back
  to life if the post returns to draft through `unpublish` or `restore`.
  Post deletion acquires the post row before deleting preview-token and comment
  projection children, matching the lock order of their writers.
  The Blog-to-Forum demotion owner locks the same source post before reading its
  translations and keeps the lock through source deletion, so the destination
  cannot copy one revision and then delete a newer source revision.
- Retention is tenant-scoped and oldest-expiry-first, with token ID as a
  deterministic tie-breaker. Cleanup selects only IDs and rechecks tenant and
  expiry at deletion; expired-tenant discovery groups IDs in SQL.
  `cleanup_expired(storage, limit)` (limit clamped to
  `MAX_PREVIEW_TOKEN_CLEANUP_BATCH` = 500) is drained by the `blog_preview_token_cleanup`
  module-work registration of `src/services/scheduler.rs`, and deleting a post removes its tokens through
  the `fk_blog_preview_tokens_post` cascade. Like every Blog worker it runs only in host modes
  `full`/`worker`.

## Admin post listing

- `posts(filter:)` exposes the tenant's posts as keyset pages: `after`/`perPage` plus
  `sortBy` (`PUBLISHED_AT`, `UPDATED_AT`, `CREATED_AT`) and `sortOrder`
  (`ASC`/`DESC`), defaulting to `CREATED_AT DESC`. Each sort column has its own
  index from `m20261030_000002_add_blog_list_indexes`
  (`idx_blog_posts_tenant_created_id`, `idx_blog_posts_tenant_updated_id`,
  `idx_blog_posts_tenant_published_desc`, `idx_blog_posts_tenant_published_asc`), so a sorted page reads the index instead of sorting
  the table. The public listing's published-page scan rides the partial
  `idx_blog_posts_public_keyset` from the same migration.
- A cursor is bound to the sort it was issued for: reusing it with another
  `sortBy`/`sortOrder` is rejected with a validation error instead of resuming at a
  wrong position.
- The list never counts rows; `nextCursor` is present only while another page
  exists. NULL sort values come last in both directions.
- Both admin surfaces (the Leptos `rustok-blog-admin` table and the Next
  `@rustok/blog-admin` post list) expose that sort as a control. Changing the column or
  the direction clears `after` and the page history, because a cursor issued for one sort
  cannot be replayed against another.

## Bulk post operations

- Five GraphQL mutations act on a list of post ids — `bulkPublishPosts`,
  `bulkUnpublishPosts`, `bulkArchivePosts` (post publish permission), `bulkRestorePosts` and
  `bulkDeletePosts` (post delete permission). The same five operations exist over REST as
  `POST /api/blog/posts/bulk/{publish,unpublish,archive,restore,delete}` with the same
  permissions; both transports delegate to the same `PostService` bulk commands, and the
  request body is capped at 64 KiB by the host's JSON layer.
- The request is bounded at `MAX_BULK_POST_IDS` = 100 ids. The GraphQL input mirrors the
  bound with `#[graphql(validator(max_items = 100))]`, and
  `PostService::ensure_bulk_batch_is_bounded` re-checks it before any work starts, because a
  service caller is not a transport. An oversized request is refused as a validation error
  rather than truncated.
- A batch is **not** atomic across ids, and that is the contract: each id runs its own
  transition command in its own transaction with its own lifecycle event, and one id's
  failure never aborts the others. The response is per id — `succeeded`, `failed`,
  `succeededIds` and `failures { postId, code, message }` — so a caller can retry exactly the
  ids that failed.
- Every failure is reported through `BlogPublicError`, the module's single redacted public
  boundary: an `Invariant` or `Database` failure reaches the caller as the internal code and a
  generic message, never as display text naming storage internals.
- The fan-out is bounded from both sides: the 100-id cap and the per-root rate limit
  (`bulk_publish_posts`, `bulk_unpublish_posts`, `bulk_archive_posts`, `bulk_restore_posts`, `bulk_delete_posts` in
  the GraphQL rate-limit table), so one request is at most 100 transactions and 100 events.

## Moderation browser recovery

Both Blog admin clients persist the exact scoped moderation command in IndexedDB
before dispatch and recover it after closing and reopening a tab. Per-post,
tenant and actor slots use atomic compare/exchange; an old acknowledgement
cannot delete a different successor. Previous session records are imported
without changing command identity. Storage failure or conflicting records
blocks moderation rather than sending an unretained command. Browser storage
eviction or clearing site data can still lose recovery data; server receipts
remain authoritative. Creation/edit journals are unchanged.

## Known Limitations / Pending Implementation

The [HTTP test fixture](tests/support/transport.rs) wraps invalid JSON in
`raw_body`. Status-only checks can miss a malformed response. See the
[API test plan](docs/implementation-plan.md#api-test-reference).

Both admin clients retain moderation commands across ambiguous responses and tab
reloads. Confirmed failed receipts now release the retained decision through
native typed outcomes or GraphQL rejection metadata. A confirmed stale revision
has a distinct owner code and prompts a new review in both clients; other
confirmed failures remain generic rejections. Attempt-local failures
(including permission loss, receipt identity conflict and unfinished recovery)
remain uncertain and can require operator investigation. A failed live-target
preflight now permits read-only observation of the exact historical command;
new commands still require the live Blog target. Legacy deletion receipts
without surviving target evidence cannot be recovered safely. Blog moderation now
retains the observed Comments revision in both admin journals, passes it through
GraphQL/native/REST and the Comments port (including TCP), and checks it under
the owner row lock before status/no-op admission. Stale commands are rejected
without a mutation; exact receipt replay does not re-run CAS. Existing REST
comment update/delete commands now require the reviewed owner revision too;
read detail provides it as a decimal string. The system-only create compensation
retains its revision-independent semantics. The standalone
Comments admin now uses the selected durable Comments port for comment moderation
with the same required CAS. Thread open/close remains a separate Comments-owned
operation with a durable owner-port receipt, reviewed revision admission and a writer fence. Its standalone admin uses the selected port and retained command journal; remaining runtime acceptance is tracked in the
[Comments implementation plan](../rustok-comments/docs/implementation-plan.md#standalone-admin-durable-moderation-2026-12-11). Blog now forwards
the authenticated moderator and permission ceiling; signed TCP delegation covers
user moderation, while the explicit system path retains the service bearer.
Receipts recorded under the previous system actor cannot be safely adopted by a
user; investigate unresolved pre-cutover commands rather than resubmitting them
with a new key. Mounted browser and owner/transport acceptance remain unverified. See the
[moderation recovery plan](docs/implementation-plan.md#moderation-command-recovery-2026-12-11).

Complete reference certification remains pending. Blog's shared test schema now
applies actual identity creation, OAuth prerequisites, Outbox, Content, Taxonomy,
all Channel migrations and Blog migrations on SQLite and PostgreSQL. The same
publication/channel/locale pagination scenario passes on both profiles.
Explicit PostgreSQL scenarios require `RUSTOK_BLOG_TEST_DATABASE_URL`; an ordinary
run reports them as ignored. Configured tests cover simultaneous edits, atomic
outbox rollback, duplicate/reordered delivery and connection/process restart.
Run `cargo test -p rustok-blog --test database_profiles -- --include-ignored`
to verify embedded Taxonomy category and tag lifecycles on PostgreSQL and
check the tag usage count after two concurrent removals.
These scoped results do not certify the full platform migrator or remote FBA.

Leptos Page Builder binds Blog-owned catalog, validation and preview transports.
Its shared editor still needs visual widget rendering, localized property labels
and Blog admission to the Page Builder FBA registry. Both Blog admin clients now
construct partial edits from the loaded target-locale snapshot and required
revision; acknowledged writes consume that snapshot before a separate reload.
Both storefronts compose reaction and comment surfaces. Scoped core, transport
and client checks do not establish mounted browser or accessibility parity. The
[reference acceptance plan](docs/implementation-plan.md#reference-readiness-review-2026-11-05)
records the findings, execution evidence, and the sequence before scaffold
extraction.

The following limitations are tracked in the module backlog:

- Comment lifecycle events now invalidate the Blog count projection; the handler
  reads the current approved/non-deleted total from CommentsThreadPort and writes
  an absolute count. ULIDs are exact-delivery identities only. The durable
  `blog_posts.comment_projection_revision` fences both event delivery and
  reconciliation, including unchanged counts; receipt retention does not own
  the generation. The forward migration seeds it from the maximum receipt
  revision. Stop old Blog projection writers before migration and start only
  the upgraded writers afterward. Existing persisted counts
  are repaired by the bounded `blog reconcile-comment-counts` operator command;
  running the command for every tenant and verifying the resulting counts
  remains a deployment acceptance task.
  PostgreSQL execution evidence for the new concurrency/replay/retention behavior
  is also pending. A previous degraded snapshot fallback could expose stale comment
  bodies or moderation state during an owner outage. Blog now fails closed: degraded
  responses contain no items, set `cachedSnapshot=false`, and both storefronts
  suppress comment items and writes. The transition-only cache is bounded to
  250ms per read/write so cache latency cannot stall the public response. The
  cache writer remains temporarily for cutover verification; remove it after
  persisted-count reconciliation. The
  [owner plan](docs/implementation-plan.md#comment-projection-causal-ordering)
  tracks the remaining acceptance work.

- Blog-to-Forum demotion accepts only published or archived posts: drafts and
  scheduled drafts are rejected because Forum has no equivalent private draft /
  scheduled-publication state. Published posts become Open topics and archived
  posts remain Archived. Conversion also remains blocked when either side has
  comments/replies until Forum adopts the canonical richtext contract.
- No server-side text search or facets for the post list.
- The rich-text body has no inline images, tables, or embeds.
- Readers cannot edit, delete, or report comments, and comments send no
  notifications.
- No trash or revision history. Draft preview exists through
  preview tokens (see "Preview tokens" above).
- Tag and category archives are query-string filters without their own pages.
- Anonymous REST read access is not available.
- Newsletter, membership, and paid content are not available.
- Reactions are limited to `like` on posts.
- Post creation and editing have durable owner receipts. Both editors retain
  the original command in the tab for exact retry after an uncertain response.
  Closing the tab or clearing its storage can lose the pending request.
  Retained edit patches are retried as recorded, not rebuilt from the displayed
  post after reload. Mounted response-loss evidence remains a reference acceptance gate.
- Preview reads have no audit trail;
  the token lifecycle itself is closed — a token of a post that left `draft` is revoked by the
  transition (see "Preview tokens").
- Bulk post operations run one transaction and one lifecycle event per id inside the request, so a
  batch is not atomic across ids and a request that dies mid-way leaves the remaining ids
  unprocessed; a queue-based bulk command that resumes is not implemented. The fan-out is bounded by the [100-id cap and the per-root rate limit](#bulk-post-operations).
- A route row whose post disappeared stays in the database until `blog_route_reconciliation` sweeps
  it, so the window is bounded by the host scheduler rather than by a cross-module transaction.
- The Leptos storefront now replaces a resolved retired `slug` query with the canonical slug after owner lookup. A permanent HTTP redirect still requires host-level route preflight.
- Blog Tag mutations are authorized by this module, not by the Taxonomy owner: the owner's
  `update_module_term_in_tx`/`delete_module_term_in_tx` accept a `SecurityContext` they do not
  read (`crates/modules/rustok-taxonomy/src/module_term_mutation.rs`), so
  `TagService::update_tag`/`delete_tag` enforce `Tags:Update`/`Tags:Delete` before the call and
  forward the same context. Adding `Resource::Taxonomy` enforcement to the owner is a
  cross-module policy decision (a role holding `Tags:Update` without `Taxonomy:Update` would
  stop being able to edit tags), tracked in
  [the Blog owner plan](./docs/implementation-plan.md).

## Entry points

- `BlogModule`
- `PostService`
- `CommentService`
- `CategoryService`
- `TagService`
- `graphql::BlogQuery`
- `graphql::BlogMutation`
- `controllers::axum_router`
- `admin::BlogAdmin`
- `storefront::BlogView`

## Docs

- [CRATE_API](./CRATE_API.md)
- [Module docs](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
- [Platform docs index](../../../docs/index.md)
