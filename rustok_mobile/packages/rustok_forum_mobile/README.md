# rustok_forum_mobile

Flutter module package for the storefront forum surface: the bounded
category overview, the per-category topic feed, the thread view with
replies, and the composer write path (create topic/reply plus the
read-receipt mark).

## Contract

Backed by the forum owner resolvers (`forumStorefrontCategories`,
`forumStorefrontAudienceTopics`, `forumStorefrontAudienceTopic`,
`forumStorefrontReplies`, `forumMemberCards`) with the exact semantics of
the Next.js `@rustok/forum-frontend` client (`api/forum.ts` +
`api/category-pages.ts`):

- `fetchAllCategories` collects the category tree page by page under the
  owner's bounds (100 per page, 2048 total) and enforces the same
  invariants as the Next widget: a drifting total, an incomplete page, a
  duplicate id or a run past the owner limit fails the read with the
  Next error strings. A `null` connection is a legitimate empty forum.
- `fetchTopics` transports the canonical owner selection —
  `order` (`LATEST`/`TOP`), `solvedOnly`, trimmed `search`, cursor
  `after` — and omits the page size so the tenant's `topics_per_page`
  governs. A `null` connection is an empty page, never an error.
- `fetchTopic` returns `null` for an invisible topic and for a non-UUID
  identifier (the owner route's terminal not-found), and never issues a
  request for a malformed id.
- `fetchReplies` pages the thread with the tenant's `replies_per_page`.
- `fetchMemberCards` dedupes author ids and chunks batches of 100 (the
  owner's `MAX_FORUM_MEMBER_CARD_USER_IDS` contract); an empty id list is
  a no-op without a request. The read requires a storefront session
  (`forum_topics:read`), so screens gate it through
  `forumAuthenticatedProvider` exactly like Next's `if (!token) return`.
- Topic bodies travel as `bodyPlainText` / `contentPlainText`; the rich
  `document`/`html` payloads are never selected — the mobile host renders
  the plain-text projection (the blog surface does the same) and stays
  inside the richtext capability boundary.
- A partial GraphQL response with errors is a failed read, never an empty
  forum.

## Write path

Backed by `createForumTopicWithQuotes`, `createForumReplyWithQuotes` and
`markForumStorefrontTopicRead` (`content_commands.rs` /
`storefront_read_state.rs`) with the Next composer
(`components/composer.tsx`) and read-receipt
(`components/topic-detail-view.tsx`) semantics:

- `forumPlainTextDocument` ports the owner's `RichTextDocument
  ::from_plain_text`: one paragraph per blank-line separated block, lines
  trimmed and joined with a single space, empty blocks dropped. Only this
  plain-text shape is admitted — the owner's `discussion` profile still
  validates the document server-side.
- Admission happens before any request: an empty body fails first, then an
  empty title (`title.trim()`), then the session gate — the Next submit
  order. A missing write locale fails locally as well, because the owner
  input carries it non-null; reads keep their optional locale.
- The mutation input mirrors the Next composer exactly: trimmed title,
  `tags: []`, `quotes: []`, `parentReplyId: null` for topic replies; no
  `slug`/`metadata`/`channelSlugs` are ever sent. Owner permissions
  (`forum_topics:create` / `forum_replies:create`) and the tenant scope
  stay server-side; failures surface as the Next failure copy.
- `markTopicRead` marks the opened topic once per session, requires the
  storefront session (`forum_topics:read`), omits `tenantId` like every
  storefront read, and validates the returned `topicId` echo. A failure
  stays retryable on the thread instead of failing the load.

## Hierarchy

`buildForumCategoryHierarchy` / `filterForumCategoryHierarchy` port the
Next `category-overview-hierarchy` widget logic: every descendant is
flattened under its root as a `root / child` pill path, root/slug/
description search keeps a matching branch intact (a descendant match
keeps its root as navigation context), totals aggregate the whole
visible branch, and a malformed orphan or cycle can never silently remove
an otherwise visible category.

## Screens

- `ForumScreen(onBack, onOpenCategory)` — the category overview with the
  aggregate chips (`N Root Categories`, `N Subcategories`,
  `N Total Topics`), client-side filter, per-category cards (accent,
  icon/initials, `/slug`, description, subcategory pills, topic/reply
  totals, `lang: <locale>`) and tap-through to the feed.
- `ForumCategoryScreen(categoryId, onBack, onOpenTopic, onCreateTopic)` —
  `Topic feed` / `Latest discussions` header with the `New Topic` action
  and the loaded-threads chip, the `Latest` / `Top` / `Solved` tabs, the
  discussion search, the audience topic cards (status/locale/solved/
  pinned/locked/vote badges, title, `t/<slug>`, author chip, reply count)
  and cursor `Load more topics`. An empty filtered feed offers
  `Clear filters`; an unauthenticated session never requests member cards.
- `ForumTopicScreen(topicId, onBack, onReply)` — the thread view: status
  badges, title, author chip, `Posted on …`, the opening post in the
  plain-text projection with the `#1 OP` marker and the `Reply to this
  topic` action while `canReplyToTopic` holds (a locked/closed topic shows
  `New replies are not allowed in this discussion.`), the `Replies (n)`
  list with cursor `Load more replies`, a retryable
  `Your read state could not be updated.` receipt line for signed-in
  sessions, and the owner's not-found state with `Back to Discussions`.
- `ForumNewTopicScreen(categoryId, onBack, onSignIn, onCreated)` — the
  create composer: `Topic title...` field, `Topic content` body, the
  Next submit gates (empty body → missing title → sign-in with the
  `Sign in` action) and `Create Topic` / `Posting…` submission that opens
  the created thread.
- `ForumReplyScreen(topicId, topicTitle?, onBack, onSignIn, onCreated)` —
  the reply composer under the `Replying to: <title>` header with the
  `Reply content` body, the same gates and `Post Reply` / `Posting…`
  submission that returns to the thread.

Copy is verbatim from the Next `Forum-*` fluent bundle
(`apps/next-frontend/messages/en.ftl`); an unknown status token renders
unchanged instead of being claimed as a known status (Next's
`TopicStatusLabel` rule). Member-card failures stay soft
(`Member profiles could not be loaded. Discussions are still available.`).

## Out of scope (v1)

Quote content reads and the quote/parent-reply picker (`quotes: []` and
`parentReplyId: null` are sent, as the web composer does without a
selection), a tags input (the web composer posts `tags: []`), drafts, the
Write/Preview tabs, votes, the unread feed tab, per-reply reply anchors,
the shortId/slug canonical route decision, and raw GraphQL error-message
rendering (the Next `err.message` display maps to the owner failure
copy).
