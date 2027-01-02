# Documentation `rustok-forum`

`rustok-forum` is the domain module for forum/Q&A scenarios. The module operates on
forum-owned persistence and remains an independent bounded-context boundary.

Forum Search reads current topic and reply projections. Its public discovery
constructor uses a read-only Events handle. Forum commands use the writer
selected by the host. A global Taxonomy tag refresh targets the linked topic
and its public reply documents.

## Storage binding

The host admits the current project and caller before dispatching Forum GraphQL
operations. Resolvers use the admitted `StorageScope`. Clients send operation
inputs and the shared transport handles routing and authentication.
`VoteService`, `SubscriptionService`, both merge follow-up services and
subscription reconciliation receive `rustok_api::StorageScope`.

The platform binds the existing partition on vote and subscription rows,
including automatic subscriptions, current-user summaries and merge receipts.
The policy is a singleton keyed by the physical partition. Its business
projection has no local primary key. First creation and revision-checked
updates use the category-tree writer lock. Repeated votes use a conditional
upsert that preserves the timestamp and skips projection publication when
the value matches. Automatic subscriptions preserve existing preferences.

The shared topic reader locks live rows in ID order on PostgreSQL. The
existing SQLite writer scopes and PostgreSQL advisory keys are preserved.
Clear operations retain the caller-only behavior for missing or hidden topics.
See the [implementation plan](./implementation-plan.md#storage-isolation).

Topic read state, unread counts, posting facts and merge receipts use the
same binding. The platform supplies the partition for each read and write.
One conditional update advances position and revision independently. The
timestamp advances only when the command covers both stored values.

Journal appends and reads receive the same `StorageScope` as the command.
The database allocates the shared sequence and timestamps mention events.
Command receipts, journal entries and outbox writes share the owner transaction.
Notification delivery derives the binding once from the source reference and
uses it for exact and legacy event lookups, visibility and subscription checks.

Accepted solutions and merge resolution receipts carry the same binding as
their owner command. Moderation locks the live topic before the solution key.
Structural commands lock topic rows and solution keys in deterministic order.
Restoring a topic or reply uses the original marker and timestamp from its
snapshot. The database validates archived-topic replay.

Split and fork commands receive `StorageScope` from the authenticated request.
Their GraphQL arguments are `sourceTopicId` and `input`. Both commands share
the scoped copy of topic access rules and lock the affected rows before copying
or moving replies. On replay, the same scope selects the receipt, audit items
and journal event.

Topic move binds the service to the authenticated request's `StorageScope`.
The GraphQL command takes `topicId` and `input`. Scoped queries lock placement
and category counters, and the platform binds the receipt and journal event
in the same transaction. The host-selected Taxonomy provider supplies the
category lifecycle and audience checks.

Reply-range move binds the service to `StorageScope` at admission. The host
supplies the Taxonomy provider and both admins send `sourceTopicId` and `input`.
The bound transaction moves the replies, reconciles counters, batch-inserts
the audit and records the journal event. Both the initial response and an
exact replay return the stored receipt.

Localized slug rename uses the authenticated request's `StorageScope` for
the topic and translation locks, route and alias lookups, alias insertion and
projection invalidation. The old path redirects to the current canonical
route. Repeating the normalized slug returns the current descriptor with
`changed = false` and a null alias ID.

Topic route resolution uses the same `StorageScope` for live translations,
historical aliases, merge redirects and the current deletion generation.
Both storefront GraphQL route fields accept `locale`, `shortId` and `slug`.
The host derives the binding from the request, including anonymous reads.

Topic and reply deletion and restoration use the admitted `StorageScope` for
the owner transaction, recovery snapshots and projection invalidation. Topic
deletion also binds the route tombstones and their disclosure generation.
Moderation uses the same reply-removal operation. SQLite acquires the writer
slot before reading lifecycle state. PostgreSQL serializes against the
category, topic and reply operations with the existing lock keys.

Topic and Reply reads, creates and updates receive the same admitted
`StorageScope` in REST, GraphQL and native transports. The binding scopes
localized content, quotes, channel filtering, locale enumeration and attached
Flex access. Storefront lists and exact reads share the channel predicate.
The existing cursor scope preserves its encoded identity.
Creation and import supply the partition through platform inserts.
Import resolution/preparation and export inventory/planning/reading retain
the admitted `StorageScope`. The single import executor validates the
prepared scope and exact deleted-reply facts before applying writes.
It requires the selected Taxonomy owner, and the platform writer keeps
category, topic, reply, Flex and projection work in one transaction.
The serialized export fragment keeps the existing wire partition field. Edits
check the partition in the write and retain their revision and policy checks.

Managed category audience get/set use a single `StorageScope`-bound owner,
the same selected ancestry and normalized selector writer as creation and
moderation policy. Replacement and projection invalidation share the
platform writer transaction; an absent or foreign category never reaches
the selected hierarchy provider.

Category audience reads (exact, list, tree and selected category) and
public discovery (Category, Topic, Reply) now receive the same admitted
`StorageScope`. The category visibility evaluator passes it into the
inherited hierarchy and normalized policy reader, including the original
subscription transaction. The selected Taxonomy/Modules/facts adapters still
receive the exact portable wire identity; that identity is derived only from
the admitted binding. Search projection entrypoints derive the binding once
before the public discovery check and pass it to each candidate. SEO's bulk
and sitemap discovery checks use the same binding as route descriptors.
No Tenant language or runtime package has been added.

Search (FORUM-23B2A / FORUM-23B2B) uses a single audience-aware owner:
`ForumSearchCategoryAudienceScopeService` delegates to
`ForumCategoryAudienceReadService` for the public or authenticated tree.
The B2A `CategoryHierarchy` is only a pure expander, not a second authority.
The Forum-only Search entrypoint accepts at most ten raw selected roots before deduplication,
keeps the canonical 512-node, depth-16 category tree, requires `forum_categories:list`,
and prunes archived or denied ancestors. Role, trust, Channel, Groups and
explicit user allow/deny use the current inherited audience; absent evidence
fails closed. Search does not query Forum tables. PostgreSQL execution remains open.

FORUM-20BJ / FORUM-20BO: the selected Search embedded source retains one
`StorageScope` through the three bounded phases of category, topic and reply
locale enumeration, exact routes and public author summaries. The selected
Taxonomy category batch must return exact identities and unique canonical
locales; category cursors use sorted locale identities. Public authors require
matching public profile evidence. Independent `forum_reply` Search documents
use the selected anonymous-public reply read and omit pending, rejected, deleted
replies. Topic refresh rebuilds the topic and all child replies together via the
temporary staging table; projection invalidation events (FORUM-20BK) preserve
the original transaction and revision. No new root event or reindex target string.
FORUM-24Q supersedes the original UUID query navigation:
`/{locale}/forum/t/{short_id}/{slug}?reply={reply_id}`.
It does not rebuild the topic path or retain a UUID compatibility fallback.
Published storefront searches filter on `is_public = TRUE` and admin global
results require `FORUM_REPLIES_READ`. FORUM-20BP continues runtime evidence.
Explicit reindex requests support scope rebuild with the existing Search driver.
The selected source uses rustok-core and the embedded Search contract and
does not gain a Search crate or hard runtime dependency; `Cargo.lock` is unchanged.

Operator reconciliation uses one admitted `StorageScope`, shared
`ReconciliationExecutor` and one read-only snapshot per page for counters,
mentions, subscriptions, accepted solutions and the Forum side of Media
holds. Exact Media operator/scope, page ordering and cursor are checked
before local SQL. The reverse Media lookup runs after the snapshot closes,
only for the actual page (never lookahead) and within the same deadline.
Exhausted cursors retain their last position. The report is diagnostic:
no cross-owner repair, hold release or retain. The historical route alias
repair uses the same admitted scope in the receipt query and canonical route
writer, with a platform write transaction and awaited rollback.
Operator transport locale comes from the host request or neutral platform
vocabulary, not Tenant language policy.

Deferred notification recipient lookup and Reactions subject resolution
carry one admitted `StorageScope`. The recipient host capability owns exact
user/RBAC facts only: it must reflect the original caller locale, channel,
correlation and tracing identity, bound roles/permission claims, and never
extend the selected deadline. The selected resolver has a hard bounded
wait and passes the remaining time to audience facts. Reactions uses qualified
live-row reads, the canonical settings DTO, current audience admission and
local revalidation, resource Read rights and the same owner content-revision
queries as storefront and attachments. No separate reaction revision store
or Tenant authority is introduced. The notification source requires the selected recipient authority: withdrawal
returns retryable capability unavailable, never anonymous delivery/open or an
empty completed audience. Topic/reply descriptors carry only identity metadata;
real recipient permissions and current audience remain mandatory.

Forum public SEO resolves selected Channel language proof independently of
project isolation and current audience. Configured exact saved translations
are selected before metadata mapping; excluded language routes and alternates
are not public. Authoring and neutral inventory retain translations. Persisted
Channel-scoped sitemap remains separate. GraphQL/native exact Category and
Topic route admissions now bind Channel language (including redirect chain
and absence vs Gone). GraphQL selected Topic and native Topic revision use
the same language selection and post-hydration audience owner. Public and
personalized/unread Topic lists share exact Channel candidate
selection before keyset paging and refuse cursors from prior policy revisions.
The mixed native widget shares the Topic owner and neutral request default;
the category tree, flat list and exact detail also use the same selected
Taxonomy copy and prune a branch whose ancestor has no admitted saved
translation. Reply body and its exact localized relation revision now use
the same selected Channel policy and owner snapshot; public and authenticated
GraphQL, native aggregate and native continuation/revision reads filter exact
saved candidates before keyset lookahead, and reject stale or foreign Channel
cursors. No independent authoring translation is deleted. REST and GraphQL
owner content reads now use independent requested locale and the neutral
platform display fallback rather than Tenant defaults; explicit translation
authoring remains independent. Public historical quote REST, GraphQL, and
native resolution require the selected Channel proof for the exact asserted
saved revision locale, without substituting a different snapshot. Independent
owner quote inspection remains authorized separately. REST and native Admin
Widget Preview take admitted StorageScope and exact Channel proof. The topic
preview filters and rechecks localized selected entries before calculating
offset/total; topic detail and reply stream share the exact audience owners.
Widget cursor syntax uses the same envelope as the reply owner, which always
checks the exact scope on continuation. Member cards now carry admitted
StorageScope, the defining Profiles audience type and selected Channel
presentation hints without a Tenant default; the Profiles owner retains the
privacy and preferred-locale decision. Native Topic continuation selects
the same policy and Taxonomy provider as the first page. Required route
locale syntax is validated before selected publication admission. Persisted
scoped sitemap remains a separate SEO-owner transition.

Topic richer-audience policy get/set, audience admission and the post-read
recheck use the same admitted `StorageScope`. The inherited hierarchy and
local normalized selectors are read through one bounded policy loader;
structural merge recovery reuses the same writer with the source timestamp.
Category-tree, Topic row and advisory locks retain their original order
and database identities. Notification/Reactions/Search adapters bind the
selected request or reference at ingress. The exact read admission itself
is bound to its original storage identity; a foreign recheck never reaches
the owner. Topic policy replacement and standalone reconciliation reserve
the SQLite writer through the platform's transaction helper.

Category Topic-create, Category Reply-create and Topic Reply-create
policy management and authorization take the admitted storage binding.
The inherited creation policies share the bounded ancestry resolver and the
common normalized selector writer; command facts resolve in one owner
resolver with local deny/allow/role precedence. Foreign category and borrowed
Topic identities are refused before Taxonomy reads. Reply creation and
structural split/fork/reply-range move share the ordered reply-create scope
lock in its defining policy owner. All writes retain the caller transaction
and the existing database lock identity; the independent creation and
visibility policy tables remain separate.

Moderation audience policy and authorization use that same admitted storage
binding and the common bounded category ancestry and selector materializer.
Exact topic/reply reads carry the binding before reaching the selected
hierarchy. The shared command facts resolver retains explicit deny/allow and
role precedence. Native moderation commands bind their writer transaction
once, retain the category and solution lock order, and preserve scoped
publication/counter effects. The author solution route retains owned-update
permission checks and independent moderation policy.
The transport-facing commands and reporting service carry the original
admitted storage scope, not a raw installation identity. Reports bind
reporter and scope before target lookup, preserve the selected hierarchy and
revision in the read transaction, then call selected Moderation intake only
after releasing it. Native SSR and GraphQL use the same Taxonomy selection.
The trusted moderation application likewise binds storage once at ingress.
The platform writer holds the original parent/subject/revision lock order;
receipt completion is atomic with owner effects, and exact historical replay
validates the stored decision and revision without opening a new write.

Category route reads use the admitted `StorageScope` for Taxonomy's alias
lookup and Forum's active-category check. GraphQL accepts
`forumStorefrontCategoryRoute(locale, slug)`. The native and GraphQL
storefronts apply the current audience and channel checks before disclosing
the canonical path or redirect.

Category create and update bind Forum writes, Taxonomy copy and redirects, and
projection invalidation to the admitted `StorageScope`. The owner builds the
response inside that transaction. GraphQL accepts `input` for create and
`id` and `input` for update. REST and Starter import use the same owner.

Category archive, delete and restore use the same admitted binding for the
subtree, lifecycle rows and invalidation. GraphQL accepts `categoryId` for
archive and restore and `id` for delete. Archived routes and redirects become
visible again after restore. A repeated archive or restore preserves the
current state without publishing a new invalidation.

The category owner uses `StorageScope` for selected reads, pagination, the tree,
locale enumeration and hierarchy commands. Category membership, archive markers
and topic policy rows use the platform partition. Taxonomy supplies the canonical
parent, sibling order and localized copy through the selected owner port.
The category tree writer serializes placement with lifecycle and policy changes.

### FORUM-21Q reply-branch fork owner

The [fork owner contract](../contracts/forum-topic-fork-owner.json) preserves
the original branch and copies the selected replies and their provenance into
the new topic. Copied reply IDs are deterministically derived from the operation
and source reply. The `forum.topic.forked` event and immutable audit commit in
the same transaction.

### FORUM-21U topic fork GraphQL transport

The [fork transport contract](../contracts/forum-topic-fork-graphql-transport.json)
has status `source_ready_maintainer_execution_pending`.
`forkForumTopicReplyBranch` requires `forum_topics:manage` and calls
`ForumTopicForkService::fork_reply_branch` with the admitted binding.
An exact replay returns the immutable owner receipt after audit and event
verification.

### FORUM-21V topic split admin composition

Leptos and Next-admin call `splitForumTopicReplies`. An unchanged retry
retains both UUIDs for the operation and destination. The owner remains
authoritative for the selected replies, access checks and counters.

### FORUM-21W topic fork admin composition

Both admin clients call `forkForumTopicReplyBranch`. An unchanged retry
retains both UUIDs. The server resolves the complete branch from the selected
root. The client page is a preview.

### FORUM-21K topic merge GraphQL transport

The [merge transport contract](../contracts/forum-topic-merge-graphql-transport.json)
covers `mergeForumTopic` and `mergeForumTopicResolvingSolution`.
Both accept `targetTopicId` and `input`. The host binds `StorageScope` from
the authenticated request before creating the merge service. Both commands use
one private `merge_topic_internal` transaction to move replies and reconcile
follow-up relations in that storage scope.
The second operation accepts `selectedSolutionReplyId` in the input and
records the decision in `forum_topic_merge_solution_resolutions`. On replay,
the bound receipt, journal event and solution audit verify the exact command.
The journal retains schema version 1. Incompatible replay returns
`FORUM_TOPIC_MERGE_OPERATION_CONFLICT`.

### FORUM-23B2G2B2 Search owner-revision checkpoint

The [checkpoint contract](../contracts/forum-search-owner-revision-checkpoint.json)
uses the Forum ledger to discover a binding even when its first delivery was lost.
Forum exposes up to 256 bindings and 100 revisions per respective page.
The host converts Search requests and cursors to `StorageScope` and maps the
heads back to the Search port. Offline settlement retains its separate locked
scan of counters and exact root event IDs.

PostgreSQL allocates each revision and publishes the root and caused events
in the same transaction as the ledger insert. The ledger records the root ID.
Search checks delivery in a batch. A `pending`, `processing` or `retryable_error`
entry blocks progress. For missing delivery, the rebuild commits before checkpoint advancement.

### FORUM-23B2G2B3D9 Search-disabled recovery

The [recovery scenario](../contracts/forum-search-versioned-invalidation-search-disabled-recovery-proof.json)
has status `source_ready_maintainer_execution_pending`. Forum writes a category
and two topics without Search migrations. After enabling Search with zero inbox
deliveries, the expected result is one rebuild of three documents and a
checkpoint covering three revisions. Its final identity is the third root event
with outcome `rebuild_repaired`. A second sweep should perform no writes.

### FORUM-20BL visibility-scoped bulk read

The [bulk contract](../contracts/forum-visibility-scoped-bulk-read.json)
uses the admitted scope and rechecks visibility on each page.
The exact cursor version is `brv1` and includes the channel binding. A page with
`processed = 0` may return `has_more = true` because the cursor advances
over candidates. There is no native-to-GraphQL or GraphQL-to-native fallback.

### FORUM-21D topic merge read-state reconciliation

The [read-state contract](../contracts/forum-topic-merge-read-state-reconciliation.json)
records `source_ready_maintainer_execution_pending`. At most 500 source read-state rows
are discarded, including overlaps. Source positions and revisions belong to
the original topic. Existing target rows remain unchanged. The journal event,
receipt and deletion commit together. Exact replay checks the receipt, event
and empty source. A conflicting operation returns
`FORUM_TOPIC_MERGE_READ_STATE_RECONCILIATION_CONFLICT`.
Bulk reads exclude deleted and archived candidates before pagination.

### FORUM-21E topic merge tag reconciliation

The [tag contract](../contracts/forum-topic-merge-tag-reconciliation.json)
records `source_ready_maintainer_execution_pending`. The owner reads at most
500 existing source rows. A source-only tag moves with the same row `id`.
The target retains its row when both topics have the same term. The owner uses
the same `StorageScope` for reading relations, moving source-only links, deleting
overlaps, and recording the merge receipt. Each write checks the affected count
under the ordered topic and tag locks. Tags are Forum Search facets, so the
transaction also invalidates the affected projections.
Conflicting replay returns `FORUM_TOPIC_MERGE_TAG_RECONCILIATION_CONFLICT`.

Content Orchestration reads and initializes tag assignments through the
Forum topic owner inside the existing conversion transaction. Taxonomy still
resolves the terms. The Forum owner writes links in a bounded batch.

### FORUM-21G topic merge audience reconciliation

The [audience contract](../contracts/forum-topic-merge-audience-reconciliation.json)
records `source_ready_maintainer_execution_pending`. Positive role, trust,
Channel, Groups and explicit allow selectors are a union and explicit deny wins.
The database checks local policy compatibility before the merge commits.
Historical reconciliation moves a source-only layer while preserving the policy
row's `updated_at` value. Equal layers keep the target. Incompatible layers
return `FORUM_TOPIC_MERGE_AUDIENCE_POLICY_CONFLICT`.
FORUM-21G uses the canonical Forum audience limits.

- at most 4 role selectors
- at most 100 explicit allow users
- at most 100 explicit deny users

### FORUM-21F topic merge vote reconciliation

The [vote reconciliation contract](../contracts/forum-topic-merge-vote-reconciliation.json)
records the bounded command. It reads at most 10,000 existing source rows.
For the same `user_id`, the retained target vote wins. A source-only vote
moves with its original value and timestamps. The journal event and receipt
commit with the moves and deletions. An exact replay verifies the receipt,
event and empty source. A different command using that operation ID returns
`FORUM_TOPIC_MERGE_VOTE_RECONCILIATION_CONFLICT`. The reconciliation emits
no Search invalidation because the projection excludes votes.

## Canonical roadmap

[The implementation plan](./implementation-plan.md) is the single source of
truth for Forum task status, sequencing, definitions of done, the planned shared
notifications module, and cross-module release gates.

The [Forum moderation revision migration contract](./forum-moderation-revision-migration-contract.md)
documents the schema, trigger parity, and migration guarantees for Forum-owned
moderation revision fencing clocks.

The [projection invalidation contract](./forum-20bk-projection-invalidation.md)
documents the owner transaction, Events publication and backend limits.

Reply creation, import, and moderation read back the approved owner row
inside their transaction before publishing `forum.topic.replied`. The
event takes its author and visibility from that row. The check applies
through any Events transport.

`m20261203_000048_retire_forum_outbox_reply_guard` removes the legacy
visibility trigger from the local Outbox schema on PostgreSQL and SQLite.
Apply it in a maintenance window. It leaves queued events and Forum records
intact. A migration rollback restores the trigger when the local Outbox
table exists.

The historical `m20260713_000007_enforce_forum_reply_publication` step
still expects `sys_events` when replayed during a fresh installation. The
append-only migration chain retains that bootstrap prerequisite. Removing it
requires an admitted migration replacement under the
[migration consolidation guide](../../../../docs/guides/safe-database-migrations-and-squashing.md).

## Purpose

- publish the canonical Forum runtime contract for categories, topics, replies and moderation;
- keep Forum-owned transport surfaces, Q&A capabilities and UI packages inside the module;
- keep REST handlers on a narrow `ForumHttpRuntime` with explicit DB/event bus handles;
- enforce tenant-module lifecycle admission once at the Forum REST router boundary before handler dispatch;
- resolve selected merged-source topic IDs through the immutable merge receipt ledger;
- own deterministic localized topic route identity plus immutable redirect/tombstone history;
- own locale-aware category route identity plus immutable localized slug history without conflating identity and visibility authorization;
- expose manager-only move, merge, split, reply-branch fork and reply-range owners without duplicating policy;
- evolve the Forum as a taxonomy-aware and channel-aware domain with explicit observability.

## Scope

- `CategoryService`, `TopicService`, `ReplyService`, `ModerationService`;
- Forum-owned storage for categories, topics, replies, votes, solutions, subscriptions and user stats;
- transport surfaces: GraphQL, REST, Leptos admin/storefront packages and the module-owned Next-admin package;
- historical quote-content reads through one immutable-snapshot owner with GraphQL, REST and Leptos Native Server adapters;
- Forum widget contract-freeze and Page Builder consumer evidence;
- tag attachments via `forum_topic_tags` with shared vocabulary in `rustok-taxonomy`;
- visibility, moderation and user-facing derived fields in Forum read/write contracts;
- attachment relation heads/rows and Media owner-reference retention coordination; canonical Category presentation is consumed from Taxonomy rather than reimplemented in Forum.

## Topic and reply restoration

Archiving a topic locks it in the same write. Reopening keeps the lock until an
authorized operator unlocks it. The archive-lock migration also normalizes the
saved lock on archived restore snapshots. Rollback removes enforcement and
preserves those normalized values.

Delete snapshots preserve the exact prior topic status, including `pending`,
and record the authorized path for new deletions. Author requests, moderation,
and internal service operations have distinct reasons. A topic's delete reason
also applies to replies deleted with its thread. Historical snapshots with no
recorded reason remain unset. Restoring a pending topic leaves its first
publication to moderation. Migration rollback refuses to discard a recorded
reason or a pending snapshot.

Category and author counters exclude archived topics and their replies and
solutions. They continue to count pending topics and approved replies in active
threads. The counter migration reconciles rows affected by archived topics, and
solution reconciliation uses the same topic visibility rule.

## Profile changes in Forum Search

Production writers use `ProfileMutationService` to save profile changes and
`ProfileUpdated` together. The seven legacy writes on `ProfileStore`
carry Rust `#[deprecated]` diagnostics naming their replacements. The
repository also rejects direct calls in production sources.

Auth admin account deletion deactivates the user. The same transaction calls
`redact_profile_for_account_deactivation_in_tx`, revokes sessions and records
`UserDeleted` with the authenticated administrator as actor. A missing profile
still requires the event. Publication failure rolls back the transaction.
Search uses the `forum_author:<user_id>` barrier and rebuilds from current
owner state. This contract does not cover hard erasure or arbitrary
`update_user` status changes.

## Integration

- uses the portable `rustok-content-richtext` policy and `rustok-api::locale`, not the Content runtime;
- uses `rustok-taxonomy` as the canonical Category owner (identity, localized copy, hierarchy, routes and presentation);
- uses `rustok-taxonomy` as a shared dictionary for tag identity;
- uses `rustok-media-ports` for attachment reference retention, release and reconciliation; Forum does not read Media tables or link the Media implementation in production. The host still composes the Media provider.
- Forum Search takes its optional `rustok-profiles-ports::ProfileSummaryReader` from
  the distribution's runtime extensions. The selected Profiles owner decides what an
  anonymous reader may see for the exact tenant, author and document locale. Topics
  and replies omit author identity, handle and search terms when the provider is
  absent or the author is not admitted; no raw account fields are used as a fallback.
  With a configured provider, read failures and inconsistent author IDs fail
  projection instead of replacing an indexed author with an empty result.
  This changes projection composition, not account-redaction events or existing index
  data. Rebuild affected indexes before serving a distribution that removed Profiles
  if its indexes still contain previously projected author fields.
- GraphQL author presentation also uses the same optional Profiles port, with
  the request audience attached by the host. Mention resolution uses the
  narrower Profiles mention port and import preparation uses the published
  handle grammar. The host selects the reader for GraphQL, REST and native
  commands; standalone import callers bind it explicitly. Text without
  individual mentions does not require Profiles. The final identity and mention
  admission check runs on the borrowed Forum write transaction; PostgreSQL holds
  the admitted profile rows until settlement;
- reads channel availability through the host-selected `ActiveChannelSelectionPort` from `rustok-channel-ports`. Unknown, foreign and disabled channels deny public reads; a missing channel provider fails closed for channel-scoped requests without querying Channel tables. Tenant module policy and Forum-owned audience restrictions remain separate;
- the canonical `use_reactions` engagement setting is persisted in static module
  settings and consumed through the tenant-module runtime API. Forum never imports
  the `tenant_modules` persistence entity for engagement selection; Reactions remains
  optional and selected reaction mode fails closed when that provider is unavailable.
  See [`docs/architecture/settings.md`](../../../../docs/architecture/settings.md);
- selected merge reads resolve through the immutable receipt, while mutation commands keep exact identity semantics;
- `mergeForumTopic` and `mergeForumTopicResolvingSolution` remain the only admin merge command contracts;
- FORUM-21N composes those commands in Leptos and Next-admin without changing the owner, receipt or event schema;
- FORUM-21O selects direct authenticated native owner composition for Leptos SSR/hydrate while retaining GraphQL for CSR/headless with no fallback;
- FORUM-21P adds the transport-neutral selected-reply split owner with immutable receipt/event, parent-closed movement, exact access-policy cloning and counter reconciliation;
- FORUM-21Q adds the transport-neutral reply-branch fork owner with deterministic copied identities, bounded administrative revision and current relation projection provenance, source immutability and explicit non-copy policy; FORUM-21U provides its manager GraphQL transport;
- FORUM-21R connects `splitForumTopicReplies` to the split owner using the admitted `StorageScope` and `forum_topics:manage`. FORUM-21V provides the Leptos and Next-admin screens;
- FORUM-21S adds the transport-neutral bounded reply-range move owner with deterministic append positions, explicit asymmetric parent policy, unchanged reply-owned references and checked ACL/solution/counter reconciliation; FORUM-21T provides its manager GraphQL transport;
- FORUM-21T connects `moveForumTopicReplyRange` to the admitted storage and requires `forum_topics:manage`. FORUM-21X provides the Leptos and Next-admin screens with explicit source positions;
- FORUM-21U connects `forkForumTopicReplyBranch` to the fork owner using the admitted `StorageScope` and `forum_topics:manage`. FORUM-21W provides the Leptos and Next-admin screens.
- FORUM-21V composes `splitForumTopicReplies` in the module-owned Leptos and Next-admin surfaces with stable retry/target identities and no transport-local movement policy.
- FORUM-24A adds `ForumTopicRouteService`, a 16-character hexadecimal topic identity, exact-locale canonical descriptors and an append-only redirect/tombstone ledger.
- FORUM-24B composes immutable localized source-route redirects into new topic merges in the same owner transaction without changing merge receipts or events.
- FORUM-24C records immutable localized `gone` routes in the topic delete transaction while preserving existing merge redirects.
- FORUM-24D adds an explicit owner command for localized topic slug changes with atomic old-route aliases and delete/merge lifecycle resolution.
- FORUM-24E provides a bounded, cursor-resumable owner repair that ensures exact route aliases for immutable merge receipts created before FORUM-24B.
- FORUM-24F exposes localized topic slug rename through `renameForumTopicSlug(topicId, input)` using the admitted `StorageScope` and owner-defined update and ownership semantics.
- FORUM-24G composes that mutation in the module-owned Leptos and Next-admin packages without adding route, alias, merge or locale-selection policy to either UI.
- FORUM-24H exposes storefront canonical and redirect resolution with an exact category and topic audience recheck.
- FORUM-24I composes the canonical localized topic route in `rustok-forum-storefront` and the shared Rust storefront router, cuts topic-card navigation over from UUID query links, and preserves native/GraphQL selected-path parity.
- FORUM-24J records an immutable anonymous visibility and route-channel snapshot before topic deletion, seals channel scope with count and SHA-256 digest, and exposes only a boolean owner decision. The selected provider resolves both inherited base visibility and richer audience layers in the writer transaction; provider errors abort deletion instead of producing a public snapshot.
- The FORUM-24J snapshot is now generation-scoped per deletion (migration 49); restoration invalidates current disclosure without deleting old evidence. See [Forum route deletion generations](../../../../DECISIONS/2026-12-09-forum-route-deletion-generations.md).
- FORUM-24K adds a separate GraphQL route decision field, consumes the FORUM-24J boolean in GraphQL and native storefront paths, and maps only owner-authorized tombstones to private no-store `410 Gone` while preserving `404` for missing or unauthorized history. Authentication never broadens snapshot disclosure.
- FORUM-24L defines the flat `/{locale}/forum/c/{slug}` path. `ForumCategoryRouteService` uses the Taxonomy route registry and locale fallback and hides archived Forum categories.
- FORUM-24M composes explicit and name-derived category slug changes into an append-only tenant/locale route ledger, permanently reserves historical keys, and resolves exact-locale aliases before fallback current routes; transport, tombstone disclosure and SEO remain follow-up scope.
- FORUM-24N exposes visibility-safe category route decisions through additive GraphQL and native storefront transports, rechecks the canonical category through the exact audience owner, and leaves host mounting, links, HTTP status policy and SEO unchanged.
- FORUM-24O mounts the canonical localized category route in the shared Rust storefront, cuts category-card links over from UUID query selection, and applies private fail-closed `308`, `404` and `503` host policy without adding category tombstones or SEO composition.
- FORUM-24P rewrites Forum category/topic SEO canonical, alternate, bulk and sitemap routes through the route owners, recognizes localized public paths, keeps visibility rechecks exact, and composes the existing SEO head on both Rust storefront route mounts.
- FORUM-24Q cuts Forum Search navigation over to exact owner-projected localized category/topic routes, validates route envelopes centrally in Search, and leaves stale UUID route documents non-navigable until reindex without adding a compatibility fallback.
- FORUM-24R adds an executable PostgreSQL harness for the FORUM-24Q reindex handoff, exercising real owner writes, the durable Forum inbox, staged tenant replacement, canonical Search URL acceptance and cross-tenant isolation without changing runtime code.
- FORUM-24S provides an [SQLite fixture for registered native routes](../storefront/README.md#registered-route-verification) with trusted host context, owner-created aliases and fail-closed missing results.

## Attachment relation concurrency

Forum attachment relations use an independent monotonic attachment-set revision for
lost-update detection. `expected_relation_revision` is the CAS token: `0` represents
the absence of any committed relation set, while every committed replacement advances
the token. `source_revision` is only Forum content provenance and does not advance for
attachment-only changes. The immutable mention/quote relation revision stream is not
reused for attachment state.

Attachment persistence remains gated on a Media owner reference-retention/control
contract because Media lifecycle admission is a read fact and does not reserve an
asset against deletion.

## Verification

The SQLite posting and voting scenarios share
[`stored_settings`](../tests/support/stored_settings.rs). The embedded test
host provides the Modules readers for ordinary and transactional reads.
The stale preflight scenario replaces only the ordinary reader. Voting
fixtures set both cooldowns to zero when writing the test settings.

- `cargo xtask module validate forum`
- `cargo xtask module test forum`
- `npm run verify:forum:admin-boundary`
- `npm run verify:forum:storefront-boundary`
- `node scripts/verify/verify-forum-topic-route-storefront-graphql.mjs`
- `node scripts/verify/verify-forum-topic-route-storefront-mount.mjs`
- `node scripts/verify/verify-forum-topic-route-tombstone-visibility-owner.mjs`
- `node scripts/verify/verify-forum-topic-route-authorized-gone.mjs`
- `node scripts/verify/verify-forum-category-route-identity-owner.mjs`
- `node scripts/verify/verify-forum-category-slug-alias-owner.mjs`
- `node scripts/verify/verify-forum-category-route-storefront-transport.mjs`
- `node scripts/verify/verify-forum-category-route-storefront-mount.mjs`
- `node scripts/verify/verify-forum-canonical-route-seo-policy.mjs`
- `node scripts/verify/verify-forum-search-canonical-route-cutover.mjs`
- `node scripts/verify/verify-forum-search-canonical-route-reindex-harness.mjs`
- `node scripts/verify/verify-forum-native-host-route-evidence.mjs`
- `node scripts/verify/verify-forum-reply-anchor-consumer.mjs`
- `node scripts/verify/verify-forum-storefront-cursor-paging.mjs`
- task-specific owner, transport, UI and runtime commands from the canonical plan

The PostgreSQL tenant-child integrity target requires an explicitly disposable
`RUSTOK_FORUM_TEST_DATABASE_URL`; run `cargo test --locked -p rustok-forum
--no-default-features --features server --test tenant_child_integrity_postgres
-- --ignored --exact postgres_rejects_cross_tenant_forum_child_rows`.
It owns a physical template0 database, checks the exact composite foreign-key
SQLSTATE and constraint for translation, reply body and channel access, and
inserts the same rows with the valid tenant. The independently supervised
relation target uses the same explicit disposable URL; run `cargo test --locked
-p rustok-forum --no-default-features --features server --test
tenant_relation_integrity_postgres -- --ignored --exact
postgres_rejects_cross_tenant_forum_relation_rows`. It verifies exact FK
violations for votes, subscriptions and tags, the preceding named owner trigger
diagnoses for invalid solutions, unchanged outbox count and no leaked relation
rows, followed by valid same-tenant inserts. The core target now uses its own
exclusive database as well (`--test tenant_integrity postgres_rejects_cross_tenant_forum_core_relations -- --ignored --exact`).
It exercises hierarchy, localized Taxonomy identity, topic/category, reply/topic
and parent-reply admission with exact FK/trigger evidence and positive controls.
Taxonomy owns the separate append-only localized tenant-identity migration;
Forum does not alter Taxonomy storage.

The counter and reply-position concurrency targets also use independently owned
template0 databases. Run `cargo test --locked -p rustok-forum
--no-default-features --features server --test counter_integrity_postgres
-- --ignored` and repeat with `--test reply_position_integrity_postgres`.
Eight registered PostgreSQL command sessions contend behind the actual
category-tree transaction lock, with each blocker edge observed before release.
The owner-local Taxonomy read provider requires the borrowed transaction; real
Forum commands, rows, counters, Outbox publication and allocator state are
verified. The reply-position target additionally checks exact unique-index and
positive-check SQLSTATE/constraint diagnoses, unchanged state after rejection
and the next successful allocation. No database URL fallback or detached task
is permitted; the ordinary test profile ignores these explicit live cases.

The per-author cooldown concurrency contract uses the same registered-session
contention witness for two real owner commands. Run `cargo test --locked -p
rustok-forum --no-default-features --features server --test
posting_rate_concurrency_postgres -- --ignored` with the explicit disposable
URL. Both the topic and reply races require one success, one typed bounded
cooldown, exact persisted rows, translations/bodies, owner counters and
publication events, followed by a successful different-author write. Reply
allocation stays contiguous; a topic create does not start its author's reply
cooldown. No spawned task or absent-database success is allowed.

## Related documents

- [README crate](../README.md)
- [Canonical implementation plan](./implementation-plan.md)
- [Accepted Forum slug/locale decision](../../../../DECISIONS/2026-03-29-forum-slug-locale-contract.md)
- [Admin UI package](../admin/README.md)
- [Storefront UI package](../storefront/README.md)
- [Event flow contract](../../../../docs/architecture/event-flow-contract.md)

## Source owner notes

- [forum-12-postgres-runtime-proof.md](./forum-12-postgres-runtime-proof.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-16-postgres-runtime-proof.md](./forum-16-postgres-runtime-proof.md) — supervised disposable PostgreSQL proof; exact CI evidence is tracked in the test-utils plan.
- [forum-20ap-topic-descriptor-materialization.md](./forum-20ap-topic-descriptor-materialization.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-20aq-category-topic-create-audience.md](./forum-20aq-category-topic-create-audience.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-20av-reply-create-audience-enforcement.md](./forum-20av-reply-create-audience-enforcement.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-20aw-reply-create-audience-transport-composition.md](./forum-20aw-reply-create-audience-transport-composition.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-20ax-topic-reply-create-audience.md](./forum-20ax-topic-reply-create-audience.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-20ay-moderation-audience-policy.md](./forum-20ay-moderation-audience-policy.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-20az-moderation-audience-transport-composition.md](./forum-20az-moderation-audience-transport-composition.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-20ba-audience-plan-sync.md](./forum-20ba-audience-plan-sync.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-20bb-topic-audience-exact-read.md](./forum-20bb-topic-audience-exact-read.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-20bc-topic-audience-transport-composition.md](./forum-20bc-topic-audience-transport-composition.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-20bm-search-rebuild-scope-preservation.md](./forum-20bm-search-rebuild-scope-preservation.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23a8-profile-service-mutation-boundary.md](./forum-23a8-profile-service-mutation-boundary.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23a9-profile-event-aware-mutation-api.md](./forum-23a9-profile-event-aware-mutation-api.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g1-search-durable-ingest-sequence.md](./forum-23b2g1-search-durable-ingest-sequence.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g1a-search-ingest-sequence-index.md](./forum-23b2g1a-search-ingest-sequence-index.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2a-search-owner-revision-ledger.md](./forum-23b2g2a-search-owner-revision-ledger.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2a1-search-owner-revision-counter-hardening.md](./forum-23b2g2a1-search-owner-revision-counter-hardening.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2b1-search-owner-revision-source.md](./forum-23b2g2b1-search-owner-revision-source.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2b3b2-versioned-invalidation-publisher.md](./forum-23b2g2b3b2-versioned-invalidation-publisher.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2b3c-versioned-invalidation-consumer.md](./forum-23b2g2b3c-versioned-invalidation-consumer.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-24h-topic-route-storefront-graphql.md](./forum-24h-topic-route-storefront-graphql.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-24o-category-route-storefront-mount.md](./forum-24o-category-route-storefront-mount.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-24p-canonical-route-seo-policy.md](./forum-24p-canonical-route-seo-policy.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-24q-search-canonical-route-cutover.md](./forum-24q-search-canonical-route-cutover.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-26a-user-trust-state.md](./forum-26a-user-trust-state.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-26c-posting-policy-contract.md](./forum-26c-posting-policy-contract.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-26d-posting-policy-evaluator.md](./forum-26d-posting-policy-evaluator.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-26e-posting-policy-facts.md](./forum-26e-posting-policy-facts.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-26g-topic-reading-posting-facts.md](./forum-26g-topic-reading-posting-facts.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-26h-approved-posts-posting-facts.md](./forum-26h-approved-posts-posting-facts.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-26i-approved-posts-index-hardening.md](./forum-26i-approved-posts-index-hardening.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-26j-create-window-posting-facts.md](./forum-26j-create-window-posting-facts.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- # FORUM-21I/J canonical merged-topic resolution and HTTP redirect
- One source of truth
- at most 32 edges
- FORUM_TOPIC_CANONICAL_RESOLUTION_CONFLICT
- 308 Permanent Redirect
- Cache-Control: private, no-store
- FORUM-21A through FORUM-21X
- FORUM-21J
- the only source-to-target canonical edge
- Canonical merged-topic resolution and HTTP redirect
- Location: /api/forum/topics/{canonical_topic_id}
- forum_permission_denied
- [FORUM-21I/J canonical resolution and HTTP redirect]
- # FORUM-24E historical topic-merge route backfill
- [FORUM-24E historical merge route backfill](./forum-24e-topic-merge-route-backfill.md)
- # FORUM-24G topic slug rename admin UI
- `renameForumTopicSlug`
- `forum_topics:update`
- `/modules/forum/rename-slug`
- `/dashboard/forum/rename-slug`
- # FORUM-21R topic split GraphQL transport
- ForumTopicSplitService::split_selected_replies
- forum.topic.split
- [forum-21a-topic-move-owner.md](./forum-21a-topic-move-owner.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-21b-topic-merge-owner.md](./forum-21b-topic-merge-owner.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-21c-topic-merge-subscription-reconciliation.md](./forum-21c-topic-merge-subscription-reconciliation.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-21i-topic-canonical-resolution.md](./forum-21i-topic-canonical-resolution.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-21m-topic-merge-cross-category.md](./forum-21m-topic-merge-cross-category.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-21n-topic-merge-admin-ui.md](./forum-21n-topic-merge-admin-ui.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-21o-topic-merge-native-admin.md](./forum-21o-topic-merge-native-admin.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-21p-topic-split-owner.md](./forum-21p-topic-split-owner.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-21r-topic-split-graphql-transport.md](./forum-21r-topic-split-graphql-transport.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-21s-reply-range-move-owner.md](./forum-21s-reply-range-move-owner.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [FORUM-21T reply-range move GraphQL transport](./forum-21t-reply-range-move-graphql-transport.md)
- [forum-23b2g2b3d10-normal-delivery-proof.md](./forum-23b2g2b3d10-normal-delivery-proof.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2b3d11-aggregate-evidence-assembler.md](./forum-23b2g2b3d11-aggregate-evidence-assembler.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2b3d12-retained-evidence-promotion.md](./forum-23b2g2b3d12-retained-evidence-promotion.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2b3d13-link-forum-03-evidence-assembler.md](./forum-23b2g2b3d13-link-forum-03-evidence-assembler.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2b3d17-complete-link-evidence-assembler.md](./forum-23b2g2b3d17-complete-link-evidence-assembler.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2b3d18-complete-link-evidence-promotion.md](./forum-23b2g2b3d18-complete-link-evidence-promotion.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2b3d19-link-forum-03-canonical-promotion-packet.md](./forum-23b2g2b3d19-link-forum-03-canonical-promotion-packet.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2b3d2-postgres-ingress-proof.md](./forum-23b2g2b3d2-postgres-ingress-proof.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2b3d3-ack-restart-proof.md](./forum-23b2g2b3d3-ack-restart-proof.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2b3d4-raw-poison-proof.md](./forum-23b2g2b3d4-raw-poison-proof.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-23b2g2b3d5-semantic-poison-proof.md](./forum-23b2g2b3d5-semantic-poison-proof.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-24b-topic-merge-route-aliases.md](./forum-24b-topic-merge-route-aliases.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-24g-topic-slug-rename-admin-ui.md](./forum-24g-topic-slug-rename-admin-ui.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-moderation-effect-postgres-contract.md](./forum-moderation-effect-postgres-contract.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-moderation-revision-concurrency-contract.md](./forum-moderation-revision-concurrency-contract.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-moderation-terminal-concurrency-contract.md](./forum-moderation-terminal-concurrency-contract.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- publish_contract_in_tx_with_causation<C, E>
- MAX_FORUM_TOPIC_FORK_REPLIES: usize = 500
- # FORUM-21H topic merge accepted-solution policy
- FORUM-21L
- ## Explicit competing-solution resolution
- ## Append-only resolution audit
- schema version 1
- # FORUM-21L competing accepted-solution resolution
- merge_topic_resolving_solution
- forum_topic_merge_solution_resolutions
- Resolution audit ledger
- forum.topic.merged / schema version 1
- FORUM_TOPIC_MERGE_OPERATION_CONFLICT
- [FORUM-21L competing solution resolution]
- pub const FORUM_TOPIC_ROUTE_SHORT_ID_LEN: usize = 16
- # FORUM-24F topic slug rename GraphQL transport
- TopicService::rename_slug
- # FORUM-24D topic slug rename owner
- Topic slug changed
- [forum-21h-topic-merge-solution-policy.md](./forum-21h-topic-merge-solution-policy.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-21l-topic-merge-solution-resolution.md](./forum-21l-topic-merge-solution-resolution.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-24a-topic-route-identity-owner.md](./forum-24a-topic-route-identity-owner.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-24d-topic-slug-rename-owner.md](./forum-24d-topic-slug-rename-owner.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [forum-24f-topic-slug-rename-graphql-transport.md](./forum-24f-topic-slug-rename-graphql-transport.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.

Storefront topic and category route transports bind the trusted tenant, actor and channel pair before any route lookup, including anonymous and `GONE` decisions. The same envelope validator backs quote reads. A disabled routed channel returns absence in both GraphQL and native route reads; transport or context errors are not converted into successful decisions. Source regressions are authored, not executed.


### Concurrent tenant settings edits

PostgreSQL Forum mutations that consume module settings use READ COMMITTED.
The Modules owner takes its shared slug gate before the settings query even
when no tenant override exists. A concurrent settings mutation yields
`modules.static_settings_busy` rather than admitting a write on defaults.
Read-only localized quotes use their existing snapshot without row locking.
SQLite transaction behavior is unchanged.
