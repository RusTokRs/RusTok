# rustok-forum-storefront

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos storefront UI package for the `rustok-forum` module. The shared GraphQL transport handles routing and admission for reads, posting and read-state commands.

## Category and discussion pages

The forum index may have a published Page Builder section home. Category and
subcategory links go to the Forum owner's localized `/{locale}/forum/c/{slug}`
route and share the same feed UI. A category page shows its visible ancestors,
direct subcategories and topics. The topic page shows the topic's tags, a
chronological discussion, parent-post links, and the shared Table of Contents.
The outline covers the opening post and replies already returned by the
authorized cursor; it never creates a link to a hidden or unloaded post.
Both storefront timelines follow the authorized reply cursor when jumping to
the end, up to 20 requests per gesture. If more replies remain, the reader
can resume from the loaded page without starting again. Once the cursor is
exhausted, the native storefront uses a plain in-page anchor. The separate
next-page control still fetches only one page. Both rails accept a one-based
post number (1 is the opening post). If the target is past the current
window, the same authorized cursor and continuation limit apply; an absent
number is only reported after the cursor is exhausted.

The number on each reply links to the canonical topic with `?reply=<uuid>`.
Both web storefronts focus only a reply admitted by the thread's current
audience. They automatically search up to 20 additional pages, then offer to
continue from the retained cursor. If the owner cursor is exhausted without
a match, the linked reply is unavailable; the topic still renders. No reply
lookup or change to the owner transport is needed.

A topic's tag chips filter discussions with `?tag=<taxonomy UUID>`.
Both web storefronts forward that ID on the first page and all continuations,
including the unread feed. The Forum owner filters the existing tenant-scoped
tag relation before pagination and still applies the current audience policy.
The displayed label comes from Taxonomy and can change without breaking the link.
Category links keep the selected tab, tag, and applied search across the rail,
overview, breadcrumbs, and subcategories. A category alias redirect preserves the validated tag and
search query on the admitted path. Clearing the tag keeps the current category
and search query. It returns to the section home when neither is selected.

“Link to this search” reopens the query and retains the current category,
tag, and feed tab, if selected. The URL does not carry the reader's personal read state or
a page cursor. Results are filtered for the viewer who opens the link.
Clearing the link’s search filters removes them from the address and keeps
the selected category and tag. A filtered list with no matches offers to
clear the tag separately, leaving the other filters in place. Topic cards
show up to five localized tag links. Selecting a tag there replaces the current
tag while keeping the list's category, search, and tab. The topic still shows
all of its tags. Tags inside an open topic replace the tag in the destination
used by “Back to discussions”. A topic opened directly uses the forum-wide list.

A topic opened from a filtered list carries the category, tag, search, and
selected feed tab needed by “Back to discussions”. Unread state is resolved
for the signed-in viewer, not copied from the original reader. This return context does not select the
topic or a reply and is not included in the Next.js topic share action. Links
to a topic's category or ancestors switch to that category but keep the
originating tag, search, and tab.

The new-topic composer accepts optional comma-separated tag names. Tag text
follows the same category-scoped draft as the title and body, and a rejected
write retains it. Native and GraphQL send tag names to Forum's existing create
command; Forum and Taxonomy still own validation and persistence.

## Responsibilities

- Exposes the forum storefront root view used by `apps/storefront`.
- Keeps forum-specific storefront UX inside the module package.
- Participates in the manifest-driven UI composition path through `rustok-module.toml`.
- Owns dual-path storefront data access for category feeds, selected threads, reply rendering, authenticated visible-topic unread state, canonical topic-route admission, composer topic/reply writes with inline quotes, and exact historical quote-content reads.
- Provides native Leptos `#[server]` calls and GraphQL as required parallel transports selected by build profile, never as runtime fallbacks.
- Builds topic-card links with the localized canonical route `/{locale}/forum/t/{short_id}/{slug}` instead of UUID query links.
- Resolves those paths using `locale`, `shortId` and `slug`. Native and GraphQL route reads bind storage from the same routed request context.
- Resolves category paths using `locale` and `slug` in the same routed storage context. The owner returns the authorized canonical path for category redirects.
- Presents the module as a NodeBB-inspired public discussion surface.
- Ships package-owned `storefront/locales/en.ftl`, `storefront/locales/ru.ftl`, and `storefront/locales/ar.ftl` bundles declared through `[provides.storefront_ui.i18n]`; every composer and thread label resolves through `crate::i18n::t` with the locale published by `UiRouteContext`, and every label that carries a number or a slug resolves through `crate::i18n::count_message` / `crate::i18n::slug_message` so the catalog binds `$count`/`$slug` itself. A caller-side `"{count} threads"` template is not an acceptable substitute: Fluent reports a format error for an unbound argument, the shared resolver turns any format error into `Failed`, and the caller literal then wins in every locale, which silently deletes all plural variants.

## Registered route verification

The FORUM-24S [SQLite fixture](tests/native_host_route_decision_sqlite.rs)
exercises `/api/fn/forum/storefront-category-route` and
`/api/fn/forum/storefront-topic-route` on the registered native host. It
supplies `TenantContextExtension` through the host and creates historical
aliases through the owner commands. The topic route binds `StorageScope`
before lookup and disclosure. Native runtime and browser verification remain pending.

## Topic selection and continuation

`ForumTopicSelection` is a typed transport projection (`search`, `order`, `solvedOnly`,
`unreadOnly`) of the Forum list/read-state owners. Latest, Top, Solved, submitted search,
and authenticated Unread controls change the resource key; no predicate or ranking is
applied to loaded rows. Search is submitted explicitly instead of scanning the owner
on every keystroke. Controls remain mounted while the result reloads, including an
empty result, so the reader can change/reset the selection without losing input focus.
The search editor observes only changes to the applied search string: switching feed
modes does not erase unsubmitted text. Solved-topic badges use package-owned catalog
copy in English, Russian and Arabic rather than a hardcoded English label.

Both native and GraphQL initial/page requests forward the selection;
`StorefrontForumData.topic_selection` retains it so Load more cannot switch back to an
unselected feed. `read_state_available` selects the original read-state/audience owner;
an unread-only request cannot degrade to a public/full feed. A failed continuation
never switches transport or query. Category overrides are tracked inside the resource
source and clear a thread selected by the previous route. Reloads recreate the result
page state; topic and reply continuations check disposal and the complete captured
resource key (category, thread, locale, refresh nonce and selection) both before
dispatch and after completion. Initial results carry the originating request key
alongside the data; a retained Suspense result never adopts the current key when it
mounts or updates read-state availability for a newer selection. A retained result
cannot accept an old page or error during reload. Composer drafts belong to the
mounted Forum view, not the reloading results.

The GraphQL category connection reads `pageInfo.totalCount`; `total` is only the
package's internal projection, never a GraphQL connection field. Actual embedded
headless documents are validated by the Forum schema contract test, and response
fixtures exercise the category mapping. See the
[owner feed decision](../../../../DECISIONS/2026-10-17-forum-topic-feed-selection.md).

## Mounted Auth isolation

The mounted discussion surface belongs to a single verified Auth generation.
An unresolved projection mounts neither guest nor authenticated content. A
confirmed guest retains public reads but not write admission; authenticated
reads carry the verified bearer and tenant in GraphQL or use the Auth-owned
native client. Scoped native reads validate the expected audience against
server-authenticated identity; a guest request cannot borrow a foreign cookie.
The existing host-facing route and read entry points remain available.
The mounted composer, pagination, read-state, report and historical-quote
actions reject stale scopes before dispatch and publication. Changing the
Auth generation retires the draft and all mounted results. These fences do
not cancel already dispatched commands. Mounted browser and dual-transport
verification are still required.

## Entry Points

- `ForumView` - root storefront view rendered from the host storefront slot registry.
- `resolve_storefront_topic_route` - selected-path canonical/redirect resolver used by the storefront host.
- `fetch_storefront_quote_content` / `fetch_storefront_quote_content_owner` - exact-locale historical quote reads through the selected Native Server or GraphQL transport.

## Interactions

- Consumed by `apps/storefront` via manifest-driven `build.rs` code generation.
- Uses build-profile-selected native `#[server]` calls with GraphQL selected path and shared host libraries such as `UiRouteContext`.
- Keeps GraphQL `forumStorefrontTopicRoute` and native `forum/storefront-topic-route` aligned on `ForumTopicRouteService` plus `ForumTopicAudienceReadService`.
- Keeps GraphQL `forumQuoteContent` / `forumQuoteContentOwner` and native `forum/storefront-quote-content` / `forum/storefront-quote-content-owner` aligned on `ForumQuoteContentReadService`. Both paths pass exact target, relation revision and locale; neither falls back to current content or another locale.
- The Next.js `QuoteTooltip` calls `forumQuoteContent` with the revision ID returned with the displayed document and creates a pinned relation only if the exact snapshot matches the document, locale, title and captured selection. Missing or stale snapshots remain text-only. The existing Leptos full-reply quote button verifies only the displayed revision against the rendered effective locale and complete RichText document. A stale or unavailable snapshot stays text-only; a late lookup cannot reopen or mutate a replaced editor. There is no separate selection tooltip.
- Keeps GraphQL `createForumTopicWithQuotes`/`createForumReplyWithQuotes` and native `forum/storefront-topic-create`/`forum/storefront-reply-create` aligned on `TopicService::create_command_with_audience_context` and `ReplyService::create_command_with_audience_context`, each pinning its own `Forum{Topic,Reply}CreateTransport` label in the audience context. A failed selected transport never falls back to the other path.
- Should remain compatible with the host storefront slot and generic module page contract, including locale-prefixed routes via `UiRouteContext::module_route_base()`.
- Reads the effective locale from `UiRouteContext.locale` for chrome copy and renders server-sanitized richtext projections.
- Keeps public category/topic/reply reads as the compatibility baseline. Authenticated requests enrich only the already storefront-visible topic IDs with the canonical Forum unread owner projection.
- Rechecks the canonical route target through the exact category/topic audience owner before disclosure or SSR composition.
- Rechecks storefront visibility before marking the selected topic read. Anonymous requests never create read rows or receive synthetic unread values.
- Degrades to the public feed only when authentication or the required Forum topic permission is absent; network, HTTP, persistence and domain failures remain explicit.
- Hides deleted-route tombstones until Forum owns a visibility-authorized disclosure snapshot; the Rust host therefore returns the same public `404` for missing, hidden, deleted and `GONE` routes.
- Does not expose category-subtree or tenant-wide mark-read commands because those owner scopes are not yet narrowed to the storefront channel-visible topic set.
- A composer quote is sent as an owner relation only when it carries an exact positive source revision (`forum_storefront_quote_revision`). The Leptos Reply card uses the `quoteRevisionId` delivered in the original reply detail and verifies its exact historical snapshot without a latest-revision lookup. `verify-forum-reply-reactions-storefront-composition.mjs` still forbids fanning out `fetch_storefront_reply_current_revision` per visible reply (that lookup stays host-owned and selected-reply only). No revision number is invented: a missing quote revision stays quoted text in the body.

## Composer draft and submission contract

- Framework-independent composer state, validation and command construction live in `src/core.rs`.
  The Leptos adapter binds inputs and dispatches the selected transport only.
- In-memory drafts are scoped to topic plus parent reply, or to the posting category for a new topic.
  Switching topic, reply parent or mode saves the outgoing text/title/quotes and restores only the
  destination draft. Explicitly selecting an empty posting category moves the current new-topic
  draft; selecting a category with a saved draft preserves and restores both editors.
- A submission captures one transport command and freezes target selection and editor inputs until
  it finishes. Quote entry/removal cannot mutate that snapshot. Closing may hide the pending drawer,
  but cannot retarget it. Failure retains the draft; success clears only the submitted target.
- Drafts are memory-only for the mounted Forum view, not browser-persistent storage.

## Known Limitations / Pending Implementation

- The composer posts plain text only. Tags, explicit slug, attachments, edit-in-place, subscribe, and vote actions have no storefront transport here, so they stay unreachable in this surface while the owner already exposes some of them through GraphQL. Topic and reply report actions file `reportForumTopic` / `reportForumReply`. Quoting a reply from the Leptos thread pins the owner relation when the selected-reply quote revision is available (see Interactions).
- Topic cards show the owner status token through a localized badge
  (`forum.topic.statusOpen|statusClosed|statusArchived|statusPending`), and an unrecognized token
  is rendered unchanged rather than relabeled.
- Submit failures are shown with the redacted transport message (`Forum GraphQL request failed` / `Forum server request failed`). The owner reason stays server-side by contract, so an author cannot tell a locked topic from a cooldown in the UI.
- Both lists page forward only through the owner `nextCursor`: page sizes come from the owner
  `topics_per_page` / `replies_per_page` settings (the browser transport omits `perPage`, the server
  transport resolves them through the shared module-settings readers), appended pages are
  identity-deduplicated in `Forum{Topic,Reply}Page::append_page`, a failed page is shown inline with a
  retry instead of looking like the end of the thread, and the header count stays server-authored.
  The category overview, rail and composer load the complete audience-visible category
  tree through one bounded owner read (maximum 2048 nodes and depth 16) on both native
  and GraphQL transports. The storefront adapters flatten that tree for the shared
  category list model and reject incomplete/duplicate projections instead of silently
  hiding categories. The overview recursively exposes every descendant with its
  breadcrumb path and aggregates counts across the full branch. Selecting any loaded
  category requests an owner-filtered, cursor-paged topic feed.
- Vote and subscribe mutations stay unreachable in this surface, so `is_subscribed` and
  `current_user_vote` are not part of the read model this package renders.

## Documentation

- See [CRATE_API.md](CRATE_API.md) for full contract specification.
- See [Canonical implementation plan](../docs/implementation-plan.md).
- See [platform docs](../../../../docs/index.md).

## FFA boundary

The package keeps runtime-independent storefront policy in `src/core.rs`: canonical topic hrefs, rich-content summaries, count/slug labels, category/topic card view-models, unread badge/card mapping, accent fallback, and stable status badge class mapping. `src/transport/` remains the build-profile-selected native/GraphQL selected-path facade, while `src/ui/leptos.rs` is the explicit Leptos adapter. The host receives only visibility-admitted route DTOs and owns HTTP composition; it does not read Forum storage or alias history. `src/ui/topic_feed.rs` and `src/ui/timeline.rs` are the second half of that Leptos adapter: the feed component and the anchor-aware timeline scroller. The fast non-compiling guardrails are `npm run verify:forum:storefront-boundary` (it reads `src/ui/leptos.rs` and `src/ui/topic_feed.rs` together, so a rule cannot be satisfied in one file while the other one drifts), `node scripts/verify/verify-forum-storefront-cursor-paging.mjs`, and `node scripts/verify/verify-forum-topic-route-storefront-mount.mjs`.

Exact historical GraphQL quote reads use positive decimal strings for revision and snapshot identity; the native storefront content projection returns the same string fields. Existing composer write contracts are unchanged. Next storefront saved-reference previews no longer reject IDs merely because they exceed JavaScript's safe integer range; new quote composition still has a numeric write boundary. Runtime verification remains pending.

On a topic card, a nonzero reply count opens the standalone topic at its
replies section. The ordinary title link still opens the opening post.

The Solved badge opens the accepted reply using the same viewer-scoped
reply navigation and preserves the originating feed filters.

The accepted reply carries a localized badge in the full thread and its
preview. The badge follows the reply owner's flag without changing chronology
or displaying a reply outside the current viewer's result page. Once loaded,
the accepted reply is also labeled in the full thread's table of contents. The
full topic and preview offer a shortcut near the opening post. Loaded solutions
use a page anchor; other solutions open the full topic and follow the existing
authorized reply cursor while preserving the original list filters.
