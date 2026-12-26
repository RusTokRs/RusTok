# `rustok-blog` Documentation

`rustok-blog` is the Blog domain module for publications, Blog Category owner
state, tags, and comment integration. The module owns its persistence where the
Blog domain is authoritative and uses shared platform owners through explicit
contracts.

## Storage binding

The host resolves the active project and actor. Native requests receive
[RequestStorage](../../../libs/rustok-api/docs/README.md#storage-scope).
GraphQL checks any supplied `tenantId` against the active binding. A hint
cannot select another store. RSS uses the same native request and channel
context on both routes and fails closed if either extraction fails.

Blog services receive `StorageScope`. The platform binds physical keys on
inserts, joins and conflict targets. An update or deletion must repeat the
binding, including when releasing a previously read redirect. Translations
inherit ownership through their parent. Physical keys and foreign keys
remain in migrations. No data rewrite is required.

Public preview resolves the token digest and binding together and checks
expiry and current module availability. A routed preview restricts that
lookup to its existing binding. Scheduled work discovers candidate stores
only. Distribution checks current authorization in the publication
transaction. Search, SEO, Newsletter, Reactions, event and cache adapters
retain the identifiers required by their current wire formats.

Use `rustok-test-host` for project and module state. The application storage
guard rejects direct access to private platform tables in Blog and its
fixtures.

## Planning cursor

[The implementation plan](./implementation-plan.md) owns Blog task status and
remaining evidence. This owner documentation and accepted ADRs define the contract;
executable wiring defines the currently implemented behavior.


## Martfury-inspired public layouts

Both web storefronts use one Blog owner and its existing published-post,
Search, taxonomy and Comments reads. The list uses grid by default; the
`layout` selector accepts `compact`, `sidebar-left` and `sidebar-right`.
Articles support `article` and `feature`; the default `sidebar` provides
discovery next to the existing article content. These are presentation
variants, not new content types or alternate canonical article URLs.

Changing presentation preserves the current filter/page within the same
list or discussion. Changing a list filter clears its old page selector.
The sidebar shows up to four entries from the unfiltered public Blog
feed (which honors pinned articles), independent of Search result order.
The public archive and the reader-facing REST/GraphQL post lists exclude
published rows missing their translations before applying limits and cursors.
Editorial lists retain their own visibility and sorting rules.
A sidebar read failure has its own unavailable state and does not make the
article or listing unavailable. Plain Blog pagination remains owner-keyset
based; Search pagination still uses bounded offsets.

This does not seed or copy Martfury content, introduce guest comment
submission, or duplicate Newsletter functionality in Blog. Comments remain
authenticated and moderated. The cross-post recent-comments widget
requires a public scoped projection from the Comments owner and is not part
of this change. See the [storefront package](../storefront/README.md) for
the Leptos/GraphQL transport relationship.

## Scoped disposable database check

`cargo xtask module test blog --profile database --case creation_outbox_failure_rolls_back_and_allows_the_same_command --dry-run`
previews the existing exact PostgreSQL fixture in [post_creation_postgres.rs](../tests/post_creation_postgres.rs).
Execute only against a disposable local PostgreSQL server by explicitly
setting `RUSTOK_XTASK_DISPOSABLE_POSTGRES_URL` to its loopback control database
`postgres`; the planner passes this to the owner-specific fixture variable
without using runtime `DATABASE_URL`. The owner test creates an exclusive
database using the shared supervisor and applies foundation identity and
Outbox, selected Auth OAuth prerequisites, Content, Taxonomy, Channel and
Blog migrations. Its injected Outbox refusal leaves no post/event, then
the same command commits and replays the original identity once. The profile
does not start a platform host, browser or database service.

## Purpose

- publish the canonical Blog runtime contract for posts, Blog Category owner
  state, and tag relations;
- keep Blog-owned transport surfaces, domain services, and UI packages inside
  the module;
- evolve Blog as a channel-aware and taxonomy-aware domain without shared-table
  ownership drift;
- expose distinct `blog_posts:*` and `blog_categories:*` authority resources,
  plus the Blog-owned `tags:*` surface used by `TagService`.

## Responsibility Zone

- `PostService`, `CommentService`, `CategoryService`, `TagService`, and the Blog
  state machine;
- Blog-owned post storage, post translations, Blog Category membership/settings,
  and typed relations;
- GraphQL, REST, Leptos admin, and storefront transport surfaces;
- REST handlers consume narrow `BlogHttpRuntime` state constructed from
  `HostRuntimeContext`;
- category REST CRUD under `/api/blog/categories` requires
  `blog_categories:*`;
- `CategoryService::new(db, event_bus)` is the Category service constructor. Category settings are bounded owner extension state. Writes and persisted-state reads require a JSON object of at most 64 KiB encoded. The SQLite and PostgreSQL definitions in `m20261029_000001_create_blog_schema` enforce the shape and size at the database boundary;
- category owner mutations and tenant Blog-scope Search reindex publication
  share one transaction;
- moderation REST uses `comments:moderate` and requires the observed
  positive `expected_revision`; GraphQL transmits the revision as a decimal string;
- channel visibility for publications through selected `rustok-channel-ports`;
- Blog owns `blog_post_tags` and reads tag labels from the Taxonomy dictionary;
- a module-scoped tag update, translation, or deletion records a Search refresh
  through Events for each attached post in the owner transaction. Deletion
  enumerates the links before the foreign key cascades. An unattached tag
  produces no Search refresh. Search rereads each post by ID;
- canonical Taxonomy ownership for Blog Category localized copy, routes and
  Category projection.

Public comment reads through REST, GraphQL and native storefront normalize the
requested page to 1–10,000 and page size to 1–100 before the owner port call.
Snapshot identities use the same normalized values. Moderation retains its
independent page range and refuses offsets outside the signed database range.

## Settings status

Blog's manifest and domain code serve both tenant profiles. The platform
resolves the tenant, checks the module grant, and persists native settings
through the [Modules lifecycle contract](../../../../DECISIONS/2026-09-22-platform-module-settings-architecture.md).
Blog keeps using the trusted scope for its domain data and interprets its
settings through the existing reader. The
[Settings rollout](../../../../docs/architecture/settings.md#delivery-order-and-acceptance-gates)
uses Blog to verify the platform integration.

Blog owns the `use_reactions` static setting as durable tenant intent for its post
reaction surface. The reaction provider reads this setting through the tenant-module
runtime API and fails closed when the setting is disabled or invalid.

Comments is an optional capability provider. Blog owns its comment-surface policy;
Comments owns threads, bodies, moderation, and retention. Provider absence affects only
comment reads/writes and never Blog publication serving. Reactions remains independently
optional and follows the same owner-bound capability model.

## Canonical source layout

Blog is the first strict native-module source-layout reference. Physical placement
is responsibility-oriented while public Rust paths remain deliberate owner API:

- module/runtime registration: `src/module.rs`;
- domain policy: `src/domain/`;
- owner DTOs: `src/dto/`;
- persistence: `src/entities/` and `src/migrations/`;
- application services: `src/services/`;
  category operations share `src/services/category/`, with public service wiring
  in `owner.rs`, writes in `commands/` and projection reads in `name_projection.rs`;
- platform capability adapters: `src/integrations/`;
- GraphQL and HTTP adapters: `src/graphql/` and `src/controllers/`. The
  GraphQL type mappings keep their private contract tests in
  `src/graphql/types/tests.rs`;
- crate facade and stable re-exports: `src/lib.rs`;
- public integration suite: `tests/integration/main.rs` declares scenario
  modules for posts, taxonomy, comments, and public contracts. Run the entire
  suite with `cargo test -p rustok-blog --test integration`. An exact name filter
  includes the scenario module, for example
  `comments::test_blog_comment_surface_policy_preserves_comment_data`.

Unused canonical slots are not created. Nested feature modules are preferred when
a responsibility grows, and the enrolled reference profile is checked by
`npm run verify:module-source-layout`.

### Reading and extending the reference

Follow one actual operation before copying its structure. For post creation,
start at `src/dto/post.rs`, then
`src/services/post/commands/create.rs`, `commands/create/transaction.rs`,
`repository.rs`, and the owner migration builders. The parent command admits the
caller-retained identity through the shared SQL operation receipt; the transaction
implementation owns the domain writes. The application service checks authority and input bounds, writes
base/localized/route/relation state and durable events in one transaction, and
returns acknowledgement after commit. Transport adapters map context and errors;
they do not acquire ownership of those rules. UI command construction belongs in
the module's pure `core/`, with native and GraphQL IO behind `transport/`.
The [creation contract](../CRATE_API.md#replayable-post-creation) and
[edit contract](../CRATE_API.md#replayable-post-editing) explain which outcomes
permit another logical command and why ordinary transport errors do not.
Editing uses the same receipt lifecycle in `commands/editorial.rs` and the
transactional owner write in `commands.rs`.

| Concern | Existing connection and extension point | Boundary to preserve |
| --- | --- | --- |
| Lifecycle, permissions and runtime registration | `src/module.rs`, `src/services/rbac.rs`, `rustok-core`, `rustok-api` | Register typed resources and runtime capabilities; retain owner-service authorization after transport preflight. |
| Persistence and locale writes | `src/services/post/commands/`, `repository.rs`, private `src/entities/`, `src/migrations/` | A requested read locale is not write authority. Require explicit copy changes, Patch semantics and the loaded business revision. Add constraints and declared migration prerequisites with schema changes. |
| Route aliases and demotion | `BlogPostRouteOwner`, `delete_demoted_post_in_tx`, route guard migrations | Blog-post aliases are tenant-bound. PostgreSQL route writes lock the target post before claiming a route; every delete purges Blog aliases before removing the post. Demotion publishes `TargetDeleted` and installs the Forum redirect only after source cleanup. |
| Events and rollback | `TransactionalEventBus::publish_in_tx` in the command transaction; listeners in `src/module.rs` | Couple owner mutations and durable events before commit. Workers, indexes and caches consume committed events; an external call is not part of the database transaction. |
| Search and indexing | `src/services/search_projection.rs` and its factory in `src/module.rs` | Blog owns published content and current audience checks. Search owns indexed documents and ranking. Recheck current visibility instead of treating an index payload as authorization. |
| Optional Comments provider | `CommentService::from_runtime_capabilities`, `src/graphql/runtime_data.rs`, HTTP runtime composition | The host selects the neutral owner port. Missing capability has an explicit unavailable state; do not construct a private provider or read its tables. |
| Cached public comments | `src/integrations/public_comments_snapshot.rs` and its host-injected `PublicCommentsSnapshotStore` | This is a bounded transition-only snapshot writer, not a public fallback. A cache hit is deliberately discarded on Comments outage; both storefront transports return no cached comment bodies and hide the composer. Keys include tenant, post, locale, channel, page and projection revision. |
| SEO and Reactions | `src/integrations/seo_targets.rs`, `reaction_subject.rs`, registrations in `src/module.rs` | Register owner contracts and expose current identity/revision/visibility. Keep generated SEO and reaction state with their canonical owners. |
| Scheduled work and retention | `src/services/scheduler.rs` with the `runtime` feature | Register work with the runtime owner; a source file or enabled feature alone does not prove the worker was executed. |
| Media | `featured_image_url` in the post DTO and owner URL validation | Blog currently demonstrates a validated external URL, not asset upload, Media ownership, attachment lifecycle or deletion cleanup. A new asset-backed field must use the Media owner's actual contract and verify those effects. |
| Page Builder / Fly | `src/services/widget/`, `admin/src/core/page_builder.rs`, `admin/src/transport/widget.rs`, `apps/admin/src/app/page_builder_contributions/blog.rs` | Blog owns schemas, validation and read-only preview data. The host binds owner ports; Page Builder owns property controls and canvas rendering. Keep authenticated context outside widget props and do not treat JSON preview data as visual-rendering evidence. |
| UI libraries and localization | `admin/`, `storefront/`, their owner READMEs and the central FFA/i18n guides | Reuse canonical controls, forms, grid and catalogs. Preserve host effective UI locale separately from content requested/effective locales. |

For a capability without persistence, omit the entity/repository/migration chain;
do not invent a storage model to imitate Blog. For an optional integration, carry
its real unavailable/error behavior and executable tests with the selected owner
operation. The [reference acceptance record](./implementation-plan.md#reference-readiness-review-2026-11-05)
states which connections have executed evidence and which remain pending. Do not
generate placeholder adapters or publish readiness from this map alone.

## Multilingual storage contract

Blog post localization remains owner-local:

- `blog_posts.slug` is an explicitly locale-neutral canonical route identifier;
  `blog_posts` owns identity, lifecycle, relations, counters, and publication
  state;
- localized post title, excerpt, body and SEO copy belong to
  `blog_post_translations`;
- tenant default/effective locale controls resolution only and does not own
  localized Blog fields.

Blog Category localization no longer uses a live Blog translation mirror:

- `blog_categories` remains Blog-owned for module membership, settings, owner
  revision and local command invariants;
- canonical Category localized copy and route history are Taxonomy-owned;
- public/owner Category reads and Category mutation responses project canonical
  Taxonomy state;
- historical migration `000020` backfills donor Category copy into same-ID
  Taxonomy ownership;
- migration `000021` fails closed unless that ownership is present, then
  irreversibly drops `blog_category_translations` and
  `blog_translation_changes`;
- the historical `000020` upgrade path reads the donor Category copy through a
  migration-local entity; no donor translation entity remains on the Blog crate
  entity surface, and it is not a runtime source.

Changing the canonical post route key remains a language-agnostic identity
operation. Localized alternative URLs must be explicit aliases/projections.

## Category Translation / Taxonomy boundary

`BlogCategoryTranslationTargetProvider` is retired and is not registered by the
server host. The provider-era Blog change writer, change entity, PostgreSQL
harness and live donor tables have also been retired in later CAT slices.

Current Category rules:

- create/update commands synchronize canonical Taxonomy copy in the owner
  transaction;
- hierarchy commands synchronize canonical Taxonomy placement;
- delete delegates canonical Category lifecycle cleanup to Taxonomy;
- Blog reads do not fall back to retired donor translation storage;
- post `category_name` projection reads the canonical Taxonomy Category label;
- Translation-control-plane onboarding for Blog Category copy must use the
  canonical Taxonomy owner contract rather than recreating a `blog/category`
  provider.

Historical slice-98 and migration files remain provenance records. Their old
`source_ready_maintainer_execution_pending` language is superseded for this
provider because the provider/harness no longer exists.

## Permission boundary

`Resource::BlogCategories` serializes as `blog_categories`. Built-in roles,
public-read authority, OAuth content scopes, module permission registration,
HTTP preflight, and owner services use this resource. Catalog `categories:*`
and post `blog_posts:*` permissions do not grant Blog Category access.

## Integration

- uses `rustok-taxonomy` as the shared tag dictionary and canonical Blog
  Category projection owner;
- uses the neutral `rustok-comments-ports` contract for optional comment integration;
  the `rustok-comments` implementation is host-composed and Blog publication serving
  remains independent of Comments availability;
- uses `rustok-profiles` only as optional author presentation enrichment; Blog
  publication reads remain valid without the Profiles module;
- uses selected `rustok-channel-ports` providers for public visibility and
  co-located, caller-transaction reference admission. No implicit Channel
  service construction is performed;
- uses Events for transactional publication. Blog's listeners and content
  conversion commands receive the publisher selected by the host;
- uses `rustok-telemetry` for read/write observability;
- `rustok-blog/admin` embeds the owner-side post SEO panel through the shared
  `rustok-seo` capability contract.

### Newsletter content source

Blog contributes `blog` through the public
[`rustok-newsletter-ports`](../../rustok-newsletter/ports/README.md) registration
hook. It has no runtime dependency on Newsletter. The source returns only
currently published, tenant-wide articles, newest publication first regardless
of pin state. It excludes channel-restricted articles and returns the effective
locale after Blog's existing fallback rules. It never returns full article bodies.
Blog contributes the same canonical article route it publishes to SEO, separate
from the absolute URL. A tenant-wide request has no selected storefront origin,
so the source leaves the absolute article URL empty and omits relative images.

## Verification

The PostgreSQL profile, storage-identity, create/edit concurrency, localized
filter and scheduled-cursor tests use the shared exclusive disposable database
supervisor. Explicit `RUSTOK_BLOG_TEST_DATABASE_URL` remains mandatory; no
runtime URL fallback. Lock witnesses use registered one-session pools, and
each spawned contender is owned by an abort-on-drop JoinSet. The existing
scoped CI runs eleven integration cases and two exact library cases on a
job-local PostgreSQL server; this is separate from external/full-host evidence.
The isolated Taxonomy lifecycle case checks the fail-closed production Noop
cleanup port and uses an explicitly test-owned attachment witness to prove
rollback on cleanup failure and exact tenant-scoped deletion on success;
it does not claim production Flex adapter runtime evidence.



Current focused contracts cover, among other Blog behavior:

- post lifecycle and locale resolution;
- channel visibility;
- tag/Taxonomy dictionary ownership;
- RBAC enforcement for distinct post/category resources;
- Blog Category create/update/move/delete invariants, including the database-enforced settings shape and logical JSON-size ceiling;
- canonical Taxonomy Category reads and mutation responses;
- Category hierarchy synchronization;
- Category Translation provider retirement;
- donor mirror/journal write retirement;
- physical donor storage retirement after same-ID Taxonomy ownership checks;
- post Category-name projection from canonical Taxonomy state;
- GraphQL read paths, events, Comments, and state-machine behavior.

The retired Blog Category Translation provider PostgreSQL harness is not a live
verification target and must not be recreated merely to satisfy historical
slice text.

- `cargo xtask module validate blog`
- `cargo xtask module test blog`

## Related Documentation

- [README crate](../README.md)
- [Implementation Plan and Reference Evidence](./implementation-plan.md)
- [CRATE_API](../CRATE_API.md)
- [Category Hierarchy Contract](./category-hierarchy-contract.md)
- [Admin package](../admin/README.md)
- [Storefront package](../storefront/README.md)
- [Event flow contract](../../../../docs/architecture/event-flow-contract.md)

## FFA UI split

Leptos render adapters for admin and storefront live in `admin/src/ui/leptos/mod.rs`
and `storefront/src/ui/leptos/mod.rs`. Crate roots connect module layers and
re-export `BlogAdmin` / `BlogView`. Both packages expose a transport facade:
SSR/hydrate selects native `#[server]` functions and standalone CSR selects the
parallel GraphQL contract. Selected-transport failures are returned directly;
mutations are never retried through another protocol.

Next Admin Blog screens use the host's same-origin GraphQL gateway for reads
and writes. Routes pass the tenant and expected session ID to the Blog client
package. The gateway validates that context against the current session and
holds the access credential. The post list reloads through the gateway after
an acknowledged row action and keeps its route filters and cursor parameters.

## Retained slice plans

- [implementation-plan-slice-103.md](./implementation-plan-slice-103.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-104.md](./implementation-plan-slice-104.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-67.md](./implementation-plan-slice-67.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-68.md](./implementation-plan-slice-68.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-69.md](./implementation-plan-slice-69.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-70.md](./implementation-plan-slice-70.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-72.md](./implementation-plan-slice-72.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-73.md](./implementation-plan-slice-73.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-74.md](./implementation-plan-slice-74.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-75.md](./implementation-plan-slice-75.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-76.md](./implementation-plan-slice-76.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-77.md](./implementation-plan-slice-77.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-78.md](./implementation-plan-slice-78.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-79.md](./implementation-plan-slice-79.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-80.md](./implementation-plan-slice-80.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-81.md](./implementation-plan-slice-81.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-84.md](./implementation-plan-slice-84.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-85.md](./implementation-plan-slice-85.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-86.md](./implementation-plan-slice-86.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-87.md](./implementation-plan-slice-87.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-88.md](./implementation-plan-slice-88.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-89.md](./implementation-plan-slice-89.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-90.md](./implementation-plan-slice-90.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-91.md](./implementation-plan-slice-91.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-92.md](./implementation-plan-slice-92.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-93.md](./implementation-plan-slice-93.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-94.md](./implementation-plan-slice-94.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-95.md](./implementation-plan-slice-95.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-96.md](./implementation-plan-slice-96.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.
- [implementation-plan-slice-97.md](./implementation-plan-slice-97.md) — retained source-verified slice plan; compile/runtime execution not run by the implementation agent.

Nested GraphQL moderation queue reads require the live host read authority,
Blog module availability, and effective Comments moderate plus list grants.
The original actor/security ceiling reaches Comments; no System substitution.
Revalidate after reading before releasing the queue. Source regressions unrun.
