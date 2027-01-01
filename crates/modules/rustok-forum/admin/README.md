# rustok-forum-admin

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI package for the `rustok-forum` module.

## Responsibilities

- Exposes the forum admin root view used by `apps/admin`.
- Keeps forum-specific admin UX inside the module package.
- Participates in manifest-driven UI composition through `rustok-module.toml`.
- Keeps category/topic CRUD and reply reads on their explicit GraphQL transport.
- Loads complete owner-bounded topic/reply collections through opaque cursor pagination and rejects incomplete category trees before rendering.
- Selects direct authenticated native server functions for topic merge and reply creation in SSR/hydrate builds and retains GraphQL for CSR/headless builds, without fallback.
- Presents category, topic, reply authoring, localized route rename, merge, selected-reply split, reply-branch fork and reply-range move workflows as module-owned Forum pages.
- Ships package-owned `admin/locales/en.ftl` and `admin/locales/ru.ftl` bundles.
- Embeds owner-side SEO panels through `rustok-seo-panel`.

## Entry points

- `ForumAdmin` — root route dispatcher for ordinary Forum admin pages plus `/modules/forum/rename-slug`, `/modules/forum/merge`, `/modules/forum/split`, `/modules/forum/fork` and `/modules/forum/reply-range`.
- `rustok-module.toml [provides.admin_ui]` — host composition contract.

## FFA structure

- `admin/src/core.rs` owns the framework-agnostic category/topic/reply form and view policy.
- `admin/src/topic_merge_model.rs` owns merge candidate, command, receipt, validation, accepted-solution selection, and retry-identity policy without Leptos imports.
- `admin/src/topic_slug_rename_model.rs` owns localized route candidate/command/receipt mapping and bounded UI input validation without duplicating route normalization or alias policy.
- `admin/src/topic_split_model.rs` owns split command/receipt validation and the paired operation/target retry identities without Leptos imports.
- `admin/src/topic_reply_range_model.rs` owns exact endpoint/reason validation and the operation retry identity without Leptos imports.
- `admin/src/transport.rs` is the only UI-facing transport facade, selects exactly one topic-merge or reply-create transport per compile profile, and exposes slug rename, split, fork and reply-range GraphQL adapters without fallback.
- `admin/src/transport/native_server_support.rs` owns the shared trusted auth, tenant, module, permission and runtime extraction used by native Forum admin operations.
- `admin/src/transport/topic_merge_native_server_adapter.rs` calls `TopicService` plus `ForumTopicMergeService` directly after the shared native checks.
- `admin/src/transport/reply_create_native_server_adapter.rs` calls `ReplyService` directly with request-derived tenant and actor scope.
- `admin/src/transport/topic_merge_graphql_adapter.rs` preserves CSR/headless parity through `mergeForumTopic` and `mergeForumTopicResolvingSolution`.
- `admin/src/transport/graphql_adapter.rs` preserves reply-create CSR/headless parity through `createForumReply`; tenant scope is resolved from the trusted GraphQL request context unless an exact matching tenant UUID is supplied by a headless client.
- `admin/src/transport/topic_slug_rename_graphql_adapter.rs` loads bounded localized topic candidates and sends `renameForumTopicSlug(topicId, input)` with the authenticated request.
- Category create and update send `createForumCategory(input)` and `updateForumCategory(id, input)` through the authenticated GraphQL transport. The backend binds storage and returns the saved category projection.
- Category archive, restore and delete send the category ID through the same authenticated transport. The backend binds storage and applies the action to the complete subtree.
- Category drag-and-drop uses `moveForumCategory(categoryId, input)`. The shared transport supplies authentication and the owner applies the placement to the admitted tree.
- `admin/src/transport/topic_split_graphql_adapter.rs` composes `splitForumTopicReplies` and bounded candidate/reply reads without owner policy.
- `admin/src/transport/topic_reply_range_graphql_adapter.rs` composes `moveForumTopicReplyRange` without inferring owner positions or reading audit state.
- `admin/src/i18n.rs` declares the package catalog and the bound-argument resolvers
  (`count_message`, `value_message`, `thread_path_message`). Interpolated panel copy resolves there,
  never from a `"{count}"` template handed to `t()`: `fluent-bundle` records a reference error for an
  unbound placeable, the shared resolver reports the lookup as failed, and the caller literal then
  renders in every locale, which also makes the catalog's plural variants dead code.
- `admin/src/core.rs` owns the label policy behind that rule - `forum_admin_count_label`,
  `forum_admin_value_label`, `forum_admin_thread_path_label` and the reply-preview and tag-count
  label helpers - so view models take resolved strings and per-item numbers stay owner-derived.
  `verify-forum-admin-boundary.mjs` locks both halves: no `*_template` field and no component-side
  `.replace("{...}")` may return.
- `admin/src/ui/topic_merge.rs`, `admin/src/ui/topic_slug_rename.rs`, `admin/src/ui/topic_split.rs`, `admin/src/ui/topic_fork.rs` and `admin/src/ui/topic_reply_range.rs` are thin Leptos render/effect adapters.

## Transport state

[FORUM-21O native admin merge transport](../docs/forum-21o-topic-merge-native-admin.md) defines the Leptos transport selection for topic merge:

- `ssr` and `hydrate` use native server functions;
- `csr` and headless/default builds use GraphQL;
- a failed selected path is returned as an error and never triggers cross-path fallback;
- native request DTOs contain the locale or command and the observed `expected_session_id` comparison assertion, never access tokens, tenant IDs, actor IDs, permission snapshots, database handles, or event-bus handles.

Both merge paths bind the owner to the authenticated request's `StorageScope`
and the host-selected Taxonomy provider. The GraphQL mutations accept
`targetTopicId` and `input`.

Reply creation follows the same compile-profile selection. The shared
`discussion` editor produces one canonical `RichTextDocument`; native and
GraphQL adapters pass it to the same Forum reply owner and never replay a failed
write through the other transport.

Slug rename uses the additive FORUM-24F GraphQL mutation in all Leptos build profiles. The UI forwards only topic identity, the existing translation locale and the requested slug. `TopicService::rename_slug` remains authoritative for ownership, normalization, route locking, immutable alias creation, merge/delete lifecycle resolution and exact replay.

Split and fork use GraphQL in every build profile. Both mutations take the
source topic ID and the command input. The server admits the storage scope
from the authenticated request.

## Interactions

- Consumed by `apps/admin` through manifest-driven code generation.
- Mounted under `/modules/forum` with child pages for topics, categories, localized route rename, merge, split, fork and reply-range movement.
- Slug rename requires `forum_topics:update`; the GraphQL adapter and owner revalidate routed tenant and actor authority.
- Merge/split/fork/reply-range workflows require `forum_topics:manage` and retain their existing operation identity policies.
- The route rename result displays the owner-provided previous path, canonical path, locale, immutable alias ID and `changed` replay flag.

## Documentation

- See [CRATE_API.md](CRATE_API.md) for full contract specification.
- See [Canonical implementation plan](../docs/implementation-plan.md).
- See [platform docs](../../../../docs/index.md).

## Topic fork admin workflow

`/modules/forum/fork` composes the manager-only
`forkForumTopicReplyBranch` GraphQL command. The form retains operation and
target-topic UUIDs across an exact retry, rotates both when the command shape
changes, loads a bounded reply page for root selection, and displays the
immutable owner receipt. Descendant discovery, copy identity, policy cloning and
counter reconciliation remain in `ForumTopicForkService`.

## Mounted Auth isolation

The route dispatcher mounts the entire Forum admin workspace only for a verified,
authenticated Auth-owner generation. A generation change remounts the category,
topic, reply and dedicated moderation forms with fresh editor state, selection,
retry identities and receipts. Component-owned asynchronous reads and commands
check the mounted Auth scope before dispatch and on resumption; obsolete
continuations cannot update forms, refresh data or write route state. This is
client lifecycle fencing, not a rollback guarantee for a request already
committed on the server or a replacement for owner permission checks.

## Admin mutation and route integrity

The category/topic workspace uses one busy key across editor loads, saves, reply
creation, moderation and category drag/drop or subtree lifecycle commands.
Controls cannot submit a competing command or change its draft while busy.
Tree operations retain the workspace-owned completion and error state across
grid rerenders. Category creation carries its initial position in the create
mutation; existing placement changes only through the taxonomy move command,
so a metadata save cannot replay a stale form position. Topic/reply list reads
use bounded cursor pagination, and category-tree reads fail closed when the
owner-reported node count or depth does not match the returned hierarchy.
Route selection changes are deferred until the workspace is idle; stale editor
loads cannot populate a different selected route, and a completed save/delete
cannot replace a newer browser selection. A reply draft
is cleared when selecting a different topic or resetting/deleting the active
topic; reply previews are limited to the active topic. Dedicated Move, Merge,
Split, Fork, Rename Slug and Reply Range inputs stay locked during submission.
Split and Fork admit reply candidates only for the current source/locale.

User reports, cases and decisions remain in the Moderation-owned queue under
the [accepted report ADR](../../../../DECISIONS/2026-10-09-forum-user-reports-via-moderation.md).
Forum does not implement a duplicate report queue. Report intake is wired through
`ForumModerationReportPort`, but the repository currently has no
`rustok-moderation/admin` Leptos surface for report/case triage; that UI
remains a Moderation-owned product gap, not a Forum Admin route.

## Editor frame lifecycle

The topic and reply editors use independent document epochs. Loading, resetting,
changing the active locale, reconciling a topic save or clearing a reply after
success invalidates the old frame and its undo history. A queued callback from
the invalidated frame cannot write the replacement document. Save completion
preserves newer richtext input already received by the host; locale loading
rechecks topic and reply drafts before applying a replacement. Existing topic
category and slug are read-only in the ordinary editor because dedicated owner
commands manage those identities.

## Known Limitations / Pending Implementation

Mounted mutation/route race and rich-text editor runtime checks are pending.
Next-admin workflow parity and the Moderation queue's own client lifecycle
require separate verification; no changes to those owners are claimed.

Mounted account-switch, SSR/hydrate and CSR regression evidence for the admin
generation boundary remains pending. Native cookie-authenticated reply creation, merge candidate reads and merge writes
now require the exact observed direct Auth session lineage before invoking Forum
owners. The session ID is comparison metadata, not authority; actor, tenant and
permissions remain request-derived. Missing, malformed, nil, stale or non-direct
session assertions fail closed. Token rotation within the same lineage is allowed.
Native merge candidate reads share the bounded cursor collector with the GraphQL
path; duplicate items, repeated cursors and results above the 5,000-item owner
limit fail closed. Mounted mixed-account, same-user re-login and native request
evidence remain pending.

Topic editing carries the loaded exact localized relation revision as an optimistic assertion. A missing target translation asserts absence (`0`), while missing or invalid IDs on an existing localized source cannot authorize a save. The editor retains its draft on owner conflict. The topic editor shows exact saved reference metadata and stages selected removals until save, without passing target IDs through floating-point numbers or deleting historical rows. Unsaved removals block locale switching. The topic editor opens the historical title and plain text through the authenticated owner GraphQL read and validates the exact saved target identity. It drops previews on close, source/viewer changes, writes and staged removals. Reply-edit fencing/removal, new quote composition, full tag/metadata concurrency protection, live revocation of already-open previews and mounted runtime evidence remain pending.
