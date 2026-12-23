"""Source-backed contracts for the mobile Forum package and its storefront host.

The mobile documents, category pagination invariants, screen copy and host
wiring must stay aligned with the forum owner resolvers
(`crates/modules/rustok-forum`), the Next.js storefront client
(`apps/next-frontend/packages/rustok-forum`) and its English message
catalog (`apps/next-frontend/messages/en.ftl`).
"""

import re
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]

PACKAGE = "rustok_mobile/packages/rustok_forum_mobile/lib/src/"
STOREFRONT_ROUTER = "rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart"
STOREFRONT_CONTEXT = "rustok_mobile/apps/rustok_frontend_mobile/lib/app_shell/storefront_context.dart"
STOREFRONT_SURFACE_REGISTRY = (
    "rustok_mobile/apps/rustok_frontend_mobile/lib/registry/storefront_surface_registry.dart"
)
WORKSPACE_PUBSPEC = "rustok_mobile/pubspec.yaml"

OWNER_QUERY_RUNTIME = "crates/modules/rustok-forum/src/graphql/query_runtime.rs"
OWNER_AUDIENCE_TOPICS = "crates/modules/rustok-forum/src/graphql/storefront_audience_topics.rs"
OWNER_AUDIENCE_TOPIC = "crates/modules/rustok-forum/src/graphql/storefront_audience_topic.rs"
OWNER_MEMBER_CARDS = "crates/modules/rustok-forum/src/graphql/member_card_query.rs"
OWNER_MOD = "crates/modules/rustok-forum/src/graphql/mod.rs"
OWNER_MEMBER_STATS = "crates/modules/rustok-forum/src/services/member_card.rs"

NEXT_API = "apps/next-frontend/packages/rustok-forum/src/api/forum.ts"
NEXT_CATEGORY_PAGES = "apps/next-frontend/packages/rustok-forum/src/api/category-pages.ts"
NEXT_SELECTION = "apps/next-frontend/packages/rustok-forum/src/components/topic-feed-selection.ts"
NEXT_STATUS = "apps/next-frontend/packages/rustok-forum/src/components/topic-status-label.tsx"
NEXT_HIERARCHY = (
    "apps/next-frontend/packages/rustok-forum/src/components/category-overview-hierarchy.ts"
)
NEXT_COMPOSER = "apps/next-frontend/packages/rustok-forum/src/components/composer.tsx"
NEXT_TOPIC_DETAIL = (
    "apps/next-frontend/packages/rustok-forum/src/components/topic-detail-view.tsx"
)
NEXT_REPLY_AVAILABILITY = (
    "apps/next-frontend/packages/rustok-forum/src/components/topic-reply-availability.ts"
)
NEXT_MESSAGES = "apps/next-frontend/messages/en.ftl"

OWNER_CONTENT_COMMANDS = "crates/modules/rustok-forum/src/graphql/content_commands.rs"
OWNER_READ_STATE = "crates/modules/rustok-forum/src/graphql/storefront_read_state.rs"
OWNER_API_RICHTEXT = "crates/libs/rustok-api/src/richtext.rs"
OWNER_RICHTEXT_PROFILE = "crates/modules/rustok-content/richtext/src/profile.rs"

FORBIDDEN_DOCUMENT_MARKERS = ("/api/flutter", "/api/mobile", "tenantId:", "$tenantId", "$tenantSlug")

OWNER_ERROR_STRINGS = (
    "Forum category total changed during pagination",
    "Forum category page is incomplete",
    "Forum category page contains a duplicate",
    "Forum category pagination exceeded the owner limit",
)


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


def dart_const(source: str, name: str) -> str:
    match = re.search(rf"const\s+{re.escape(name)}\s*=\s*r'''(?P<body>.*?)''';", source, re.DOTALL)
    assert match is not None, f"missing Dart const `{name}`"
    return match.group("body")


def test_owner_resolvers_back_every_mobile_document() -> None:
    runtime = read(OWNER_QUERY_RUNTIME)
    for marker in (
        "async fn forum_storefront_categories",
        "async fn forum_storefront_replies",
        "require_module_enabled(ctx, MODULE_SLUG).await?",
        "super::require_public_forum_channel_enabled(ctx).await?",
        "super::resolve_tenant_scope(tenant, tenant_id)?",
        "default_topics_per_page(tenant_id)",
        "default_replies_per_page(tenant_id)",
    ):
        assert marker in runtime, f"forum query runtime missing `{marker}`"
    topics = read(OWNER_AUDIENCE_TOPICS)
    for marker in (
        "async fn forum_storefront_audience_topics",
        "category_id: Option<Uuid>",
        "order: Option<crate::ForumTopicListOrder>",
        "solved_only: bool",
        "search: Option<String>",
        "after: Option<String>",
    ):
        assert marker in topics, f"forum audience topics missing `{marker}`"
    topic = read(OWNER_AUDIENCE_TOPIC)
    assert "async fn forum_storefront_audience_topic" in topic
    cards = read(OWNER_MEMBER_CARDS)
    for marker in (
        "async fn forum_member_cards",
        "require_member_card_permission(ctx)?",
        "Permission::FORUM_TOPICS_READ",
        "user_ids: Vec<Uuid>",
    ):
        assert marker in cards, f"forum member cards missing `{marker}`"
    stats = read(OWNER_MEMBER_STATS)
    assert "MAX_FORUM_MEMBER_CARD_USER_IDS: usize = 100" in stats
    mod = read(OWNER_MOD)
    assert "pub(crate) fn resolve_tenant_scope" in mod
    assert "pub(crate) async fn require_public_forum_channel_enabled" in mod


def test_owner_write_boundary_backs_the_mobile_composer() -> None:
    commands = read(OWNER_CONTENT_COMMANDS)
    for marker in (
        "async fn create_forum_topic_with_quotes",
        "pub struct CreateForumTopicWithQuotesInput",
        "pub struct CreateForumReplyWithQuotesInput",
        "require_forum_permission(",
        "Permission::FORUM_TOPICS_CREATE",
        "Permission::FORUM_REPLIES_CREATE",
        "Permission denied: forum_topics:create required",
        "Permission denied: forum_replies:create required",
    ):
        assert marker in commands, f"forum content commands missing `{marker}`"
    # The owner input carries the plain-text body and the default-empty tag
    # and quote lists the mobile composer mirrors.
    topic_input = commands.split("pub struct CreateForumTopicWithQuotesInput", 1)[1]
    topic_input = topic_input.split("}", 1)[0]
    for field in ("pub locale: String", "pub category_id: Uuid", "pub title: String", "pub body: RichTextDocument", "pub tags:"):
        assert field in topic_input, f"topic input missing `{field}`"
    reply_input = commands.split("pub struct CreateForumReplyWithQuotesInput", 1)[1]
    reply_input = reply_input.split("}", 1)[0]
    for field in ("pub locale: String", "pub content: RichTextDocument", "pub parent_reply_id:", "pub quotes:"):
        assert field in reply_input, f"reply input missing `{field}`"

    read_state = read(OWNER_READ_STATE)
    for marker in (
        "async fn mark_forum_storefront_topic_read",
        "Permission::FORUM_TOPICS_READ",
        "Permission denied: forum_topics:read required",
        "ForumTopicReadOperation::MarkRead",
    ):
        assert marker in read_state, f"forum read state missing `{marker}`"

    richtext = read(OWNER_API_RICHTEXT)
    for marker in (
        "fn from_plain_text",
        "fn single_paragraph",
        "fn has_text",
        "deny_unknown_fields",
        "RichTextDocument::from_plain_text",
    ):
        assert marker in richtext, f"owner richtext missing `{marker}`"
    profile = read(OWNER_RICHTEXT_PROFILE)
    for marker in (
        "Discussion => RichTextLimits",
        "max_depth: 14",
        "max_nodes: 2048",
        "max_text_chars: 100_000",
        "max_json_bytes: 256 * 1024",
    ):
        assert marker in profile, f"discussion profile missing `{marker}`"


def test_next_client_semantics_and_copy_are_the_reference() -> None:
    api = read(NEXT_API)
    for marker in (
        "query StorefrontForumCategories(",
        "forumStorefrontCategories(tenantId: $tenantId, locale: $locale, pagination: $pagination)",
        "forumStorefrontAudienceTopics(",
        "id effectiveLocale categoryId authorId title slug status isPinned isLocked replyCount createdAt solutionReplyId voteScore",
        "forumStorefrontAudienceTopic(",
        "body { document html }",
        "bodyPlainText status tags isPinned isLocked replyCount createdAt updatedAt",
        "forumStorefrontReplies(",
        "contentPlainText status parentReplyId createdAt updatedAt",
        "forumMemberCards(",
        "offset += 100",
        "assertGraphqlResult",
        "result.data?.forumStorefrontAudienceTopic ?? null",
    ):
        assert marker in api, f"Next forum api missing `{marker}`"
    selection = read(NEXT_SELECTION)
    for marker in (
        "search: query.trim() || undefined",
        "order: tab === 'top' ? ('TOP' as const) : ('LATEST' as const)",
        "solvedOnly: tab === 'solved'",
    ):
        assert marker in selection, f"Next topic feed selection missing `{marker}`"
    pages = read(NEXT_CATEGORY_PAGES)
    for marker in (
        "const CATEGORY_PAGE_SIZE = 100;",
        "const MAX_FORUM_CATEGORIES = 2048;",
        "offset += CATEGORY_PAGE_SIZE",
        *OWNER_ERROR_STRINGS,
    ):
        assert marker in pages, f"Next category pages missing `{marker}`"
    status = read(NEXT_STATUS)
    for marker in (
        "open: 'statusOpen'",
        "closed: 'statusClosed'",
        "archived: 'statusArchived'",
        "pending: 'statusPending'",
        "An unrecognized token is rendered",
    ):
        assert marker in status, f"Next status label missing `{marker}`"
    hierarchy = read(NEXT_HIERARCHY)
    for marker in (
        "Flatten every descendant under its root",
        "const displayName = `${path} / ${child.name}`;",
        "A malformed orphan/cycle must not silently remove an otherwise visible",
        "root.name.toLowerCase().includes(q)",
    ):
        assert marker in hierarchy, f"Next hierarchy missing `{marker}`"
    messages = read(NEXT_MESSAGES)
    for marker in (
        "Forum-forumIndex = Forum",
        "Forum-discussions = Discussions",
        "Forum-topicFeed = Topic feed",
        "Forum-latestDiscussions = Latest discussions",
        "Forum-loadedThreads =",
        "Forum-latest = Latest",
        "Forum-top = Top",
        "Forum-solved = Solved",
        "Forum-searchPlaceholder = Search discussions...",
        "Forum-pinned = Pinned",
        "Forum-locked = Locked",
        "Forum-errorLoad = The forum could not be loaded right now.",
        "Forum-retry = Try again",
        "Forum-noTopicsYet = No topics yet",
        "Forum-noTopicsYetHint = Be the first to start a conversation in this section!",
        "Forum-noMatchingDiscussions = No matching discussions found",
        "Forum-noMatchingDiscussionsHint = No topics match your current filter tab or search keyword.",
        "Forum-clearFilters = Clear filters",
        "Forum-loadMoreTopics = Load more topics",
        "Forum-loadMoreReplies = Load more replies",
        "Forum-errorMemberCards = Member profiles could not be loaded. Discussions are still available.",
        "Forum-topicNotFound = Topic not found",
        "Forum-topicNotFoundHint = This discussion thread does not exist or may have been deleted.",
        "Forum-backToDiscussions = Back to Discussions",
        "Forum-noRepliesYet = No replies yet. Be the first to join the conversation!",
        "Forum-topicContent = Topic content",
        "Forum-postedOn = Posted on { $date }",
        "Forum-replies = Replies",
        "Forum-repliesCount = replies",
        "Forum-categoryTopicsLabel = topics",
        "Forum-totalTopics = Total Topics",
        "Forum-categoryTotalsHint = Category totals include topics and replies that may not be visible to you.",
        "Forum-noSectionDescription = No description provided for this section.",
        "Forum-subcategories = Subcategories",
        "Forum-filterPlaceholder = Filter categories or subcategories…",
        "Forum-browse = Browse",
        "Forum-statusOpen = Open",
        "Forum-statusClosed = Closed",
        "Forum-statusArchived = Archived",
        "Forum-statusPending = Pending",
        "Forum-loading = Loading…",
    ):
        assert marker in messages, f"en.ftl Forum copy missing `{marker}`"


def test_next_composer_and_read_receipt_are_the_reference() -> None:
    api = read(NEXT_API)
    for marker in (
        "createForumTopicWithQuotes(tenantId: $tenantId, input: $input)",
        "createForumReplyWithQuotes(tenantId: $tenantId, topicId: $topicId, input: $input)",
        "markForumStorefrontTopicRead(tenantId: $tenantId, topicId: $topicId, locale: $locale)",
        "result.data?.createForumTopicWithQuotes ?? null",
        "result.data?.createForumReplyWithQuotes ?? null",
    ):
        assert marker in api, f"Next forum api missing `{marker}`"
    composer = read(NEXT_COMPOSER)
    for marker in (
        "if (!richTextDocumentHasText(state.document)) {",
        "setError(forum('errorEmptyMessage'));",
        "if (state.mode === 'topic' && !state.title.trim()) {",
        "setError(forum('errorMissingTitle'));",
        "setError(forum('signInRequired'));",
        "setError(forum('errorMissingCategory'));",
        "title: state.title.trim(),",
        "body: state.document,",
        "content: state.document,",
        "parentReplyId: state.parentReplyId,",
        "tags: [],",
        "setError(forum('errorTopicFailed'));",
        "setError(forum('errorReplyFailed'));",
        "forum('posting')",
    ):
        assert marker in composer, f"Next composer missing `{marker}`"
    detail = read(NEXT_TOPIC_DETAIL)
    for marker in (
        "const markTopicRead = useCallback(async (retry = false) => {",
        "if (previous?.key === key && (!retry || previous.status !== 'failed')) return;",
        "topicId: topic.id,",
        "setReadError(forum('errorMarkRead'))",
        "void markTopicRead(true)",
    ):
        assert marker in detail, f"topic detail view missing `{marker}`"
    availability = read(NEXT_REPLY_AVAILABILITY)
    for marker in (
        "canReplyToTopic",
        "topic.status.toLowerCase() === 'open' && !topic.isLocked",
    ):
        assert marker in availability, f"reply availability missing `{marker}`"
    messages = read(NEXT_MESSAGES)
    for marker in (
        "Forum-newTopic = New Topic",
        "Forum-replyingTo = Replying to: { $title }",
        "Forum-topicTitlePlaceholder = Topic title...",
        "Forum-topicContent = Topic content",
        "Forum-replyContent = Reply content",
        "Forum-postReply = Post Reply",
        "Forum-createTopic = Create Topic",
        "Forum-posting = Posting…",
        "Forum-cancel = Cancel",
        "Forum-reply = Reply",
        "Forum-replyToTopic = Reply to this topic",
        "Forum-repliesClosed = New replies are not allowed in this discussion.",
        "Forum-signInRequired = Sign in to publish in the forum.",
        "Forum-errorMissingTitle = Please provide a topic title.",
        "Forum-errorEmptyMessage = Please enter your message before posting.",
        "Forum-errorGeneric = An error occurred while posting.",
        "Forum-errorMissingCategory = Please select a category.",
        "Forum-errorMarkRead = Your read state could not be updated.",
        "Forum-errorTopicFailed = Failed to create topic.",
        "Forum-errorReplyFailed = Failed to create reply.",
        "Forum-topic = Topic",
    ):
        assert marker in messages, f"en.ftl Forum write copy missing `{marker}`"


def test_mobile_documents_mirror_owner_operations_without_mobile_only_context() -> None:
    repository = read(PACKAGE + "repository.dart")
    categories = dart_const(repository, "forumCategoriesQuery")
    assert "forumStorefrontCategories(locale: $locale, pagination: $pagination)" in categories
    assert "pageInfo { totalCount }" in categories
    assert (
        "items { id effectiveLocale name slug description icon color parentId topicCount replyCount }"
        in categories
    )
    topics = dart_const(repository, "forumTopicsQuery")
    assert "forumStorefrontAudienceTopics(" in topics
    assert "$order: ForumTopicListOrder" in topics
    assert "$solvedOnly: Boolean!" in topics
    assert (
        "items { id effectiveLocale categoryId authorId title slug status isPinned isLocked replyCount createdAt solutionReplyId voteScore }"
        in topics
    )
    topic = dart_const(repository, "forumTopicQuery")
    assert "$id: UUID!" in topic
    assert "forumStorefrontAudienceTopic(id: $id, locale: $locale)" in topic
    assert "bodyPlainText status tags isPinned isLocked replyCount createdAt updatedAt" in topic
    replies = dart_const(repository, "forumRepliesQuery")
    assert "$topicId: UUID!" in replies
    assert "forumStorefrontReplies(topicId: $topicId, locale: $locale, after: $after, perPage: $perPage)" in replies
    cards = dart_const(repository, "forumMemberCardsQuery")
    assert "$userIds: [UUID!]!" in cards
    assert "forumMemberCards(userIds: $userIds, locale: $locale)" in cards
    for document in (categories, topics, topic, replies, cards):
        for forbidden in FORBIDDEN_DOCUMENT_MARKERS:
            assert forbidden not in document, f"document contains `{forbidden}`"
        # The rich body payloads stay owner-owned; the mobile surface selects
        # only the plain-text projection.
        assert "document html" not in document

    create_topic = dart_const(repository, "forumCreateTopicMutation")
    assert "createForumTopicWithQuotes(input: $input)" in create_topic
    assert (
        "id effectiveLocale categoryId authorId title slug status isPinned isLocked replyCount createdAt"
        in create_topic
    )
    create_reply = dart_const(repository, "forumCreateReplyMutation")
    assert "createForumReplyWithQuotes(topicId: $topicId, input: $input)" in create_reply
    assert (
        "id effectiveLocale topicId authorId contentPlainText status parentReplyId createdAt updatedAt"
        in create_reply
    )
    mark_read = dart_const(repository, "forumMarkTopicReadMutation")
    assert "markForumStorefrontTopicRead(topicId: $topicId, locale: $locale)" in mark_read
    assert "topicId" in mark_read
    for document in (create_topic, create_reply, mark_read):
        for forbidden in FORBIDDEN_DOCUMENT_MARKERS:
            assert forbidden not in document, f"write document contains `{forbidden}`"
        assert "document html" not in document
    # The documents carry no inline tenant argument: the server derives the
    # scope from the session like every other storefront operation.
    assert "tenantId" not in create_topic
    assert "tenantId" not in create_reply
    assert "tenantId" not in mark_read

    # The plain-text body port reproduces the owner's from_plain_text
    # document shape exactly (paragraph blocks, trimmed lines, empty
    # blocks dropped).
    assert "Map<String, Object?> forumPlainTextDocument(String text)" in repository
    assert "text.split('\\n\\n')" in repository
    assert "lines.join(' ')" in repository
    assert "'type': 'paragraph'" in repository
    assert "'type': 'doc'" in repository
    assert "bool forumCanReplyToTopic(String status, bool isLocked)" in repository
    assert "status.toLowerCase() == 'open' && !isLocked" in repository


def test_mobile_repository_keeps_owner_pagination_and_session_gating() -> None:
    repository = read(PACKAGE + "repository.dart")
    for marker in (
        "const forumCategoryPageSize = 100;",
        "const forumMaxForumCategories = 2048;",
        *[f"'{value}'" for value in OWNER_ERROR_STRINGS],
        "enum ForumTopicOrder {",
        "latest('LATEST'),",
        "top('TOP');",
        "if (!_uuid.hasMatch(id)) return null;",
        "final forumAuthenticatedProvider = Provider<bool>((_) => false);",
        "final forumRepositoryProvider = Provider<ForumRepository>",
        "fetchPolicy: FetchPolicy.networkOnly",
        "offset += 100",
        "userIds.toSet()",
        "bodyPlainText",
        "contentPlainText",
        "buildForumCategoryHierarchy",
        "filterForumCategoryHierarchy",
        "A malformed orphan/cycle must not silently remove an otherwise visible",
        "Next's readForumCategoryConnection(null) yields an empty page",
    ):
        assert marker in repository, f"repository missing `{marker}`"
    # The complete collection is driven by the owner bounds, not a client guess.
    collection = repository.split("Future<ForumCategoryPage> fetchAllCategories", 1)[1]
    assert "forumMaxForumCategories" in collection
    assert "forumCategoryPageSize" in collection


def test_mobile_repository_write_admission_matches_the_owner_boundary() -> None:
    repository = read(PACKAGE + "repository.dart")
    for marker in (
        "Future<String> createForumTopic({",
        "Future<String> createForumReply({",
        "Future<void> markTopicRead({required String topicId});",
        "Future<Map<String, dynamic>> _mutate(",
        "client.mutate(MutationOptions(",
        "A forum topic body must contain text",
        "A forum topic title is required",
        "A forum reply must contain text",
        "A forum locale is required for posting",
        "Forum mark-read response does not match the topic",
        "'tags': <String>[]",
        "'quotes': <Object?>[]",
        "'parentReplyId': null",
        "'title': trimmedTitle",
        "'body': document",
        "'content': document",
        "if ((document['content'] as List<Object?>).isEmpty)",
    ):
        assert marker in repository, f"repository write path missing `{marker}`"
    # Admission happens before transport: the guards precede every `_mutate`.
    implementation = repository.split("String _writeLocale() {", 1)[1]
    create_topic = implementation.split("Future<String> createForumReply", 1)[0]
    assert create_topic.index("A forum topic body must contain text") < create_topic.index("_mutate(")
    assert create_topic.index("A forum topic title is required") < create_topic.index("_mutate(")
    assert create_topic.index("A forum locale is required for posting") < create_topic.index("_mutate(")
    # The write locale is mandatory because the owner input carries it
    # non-null; reads keep their optional locale.
    assert "if (requestLocale == null)" in repository
    assert "final String? locale;" in repository


def test_mobile_screens_keep_web_copy_and_status_rules() -> None:
    screens = read(PACKAGE + "screens.dart")
    for marker in (
        "const _copyForumIndex = 'Forum';",
        "const _copyDiscussions = 'Discussions';",
        "const _copyTopicFeed = 'Topic feed';",
        "const _copyLatestDiscussions = 'Latest discussions';",
        "const _copyLoading = 'Loading…';",
        "const _copyErrorLoad = 'The forum could not be loaded right now.';",
        "const _copyRetry = 'Try again';",
        "const _copyLatest = 'Latest';",
        "const _copyTop = 'Top';",
        "const _copySolved = 'Solved';",
        "const _copySearchPlaceholder = 'Search discussions...';",
        "const _copyPinned = 'Pinned';",
        "const _copyLocked = 'Locked';",
        "const _copyNoTopicsYet = 'No topics yet';",
        "const _copyNoMatchingDiscussions = 'No matching discussions found';",
        "const _copyClearFilters = 'Clear filters';",
        "const _copyLoadMoreTopics = 'Load more topics';",
        "const _copyLoadMoreReplies = 'Load more replies';",
        "const _copyNoMatchingCategories = 'No matching categories found';",
        "const _copyNoSectionDescription = 'No description provided for this section.';",
        "const _copySubcategories = 'Subcategories';",
        "'Category totals include topics and replies that may not be visible to you.'",
        "const _copyTopicNotFound = 'Topic not found';",
        "const _copyBackToDiscussions = 'Back to Discussions';",
        "'Member profiles could not be loaded. Discussions are still available.'",
        "'No replies yet. Be the first to join the conversation!'",
        "const _copyTopicContent = 'Topic content';",
        "'open' || 'published' || 'active' || 'approved' => _copyStatusOpen,",
        "'closed' || 'hidden' => _copyStatusClosed,",
        "'archived' => _copyStatusArchived,",
        "'pending' || 'draft' => _copyStatusPending,",
        "_ => status,",
        "String forumPostedOn(String isoDate)",
        "'Posted on $formatted'",
        "count == 1 ? '$count loaded discussion' : '$count loaded discussions'",
        "forumRepositoryProvider",
        "forumAuthenticatedProvider",
        "ref.listen(forumAuthenticatedProvider",
        "'forum-categories'",
        "forum-topic-card-${topic.id}",
        "'forum-load-more-topics'",
        "'forum-load-more-replies'",
        "'forum-op-badge'",
        "'forum-not-found'",
        "'forum-back-to-discussions'",
        "'forum-clear-filters'",
        "'forum-cards-error'",
        "required this.onBack",
        "required this.onOpenCategory",
        "required this.onOpenTopic",
        # Write path: composer copy, gates and keys.
        "const _copyNewTopic = 'New Topic';",
        "const _copyCreateTopic = 'Create Topic';",
        "const _copyPostReply = 'Post Reply';",
        "const _copyPosting = 'Posting…';",
        "const _copyCancel = 'Cancel';",
        "const _copySignIn = 'Sign in';",
        "const _copyTopicTitlePlaceholder = 'Topic title...';",
        "const _copyReplyContent = 'Reply content';",
        "const _copyErrorEmptyMessage = 'Please enter your message before posting.';",
        "const _copyErrorMissingTitle = 'Please provide a topic title.';",
        "const _copySignInRequired = 'Sign in to publish in the forum.';",
        "const _copyErrorTopicFailed = 'Failed to create topic.';",
        "const _copyErrorReplyFailed = 'Failed to create reply.';",
        "const _copyErrorMarkRead = 'Your read state could not be updated.';",
        "const _copyRepliesClosed = 'New replies are not allowed in this discussion.';",
        "const _copyReplyToTopic = 'Reply to this topic';",
        "String _copyReplyingTo(String title) => 'Replying to: $title';",
        "class ForumNewTopicScreen extends ConsumerStatefulWidget",
        "class ForumReplyScreen extends ConsumerStatefulWidget",
        "required this.onCreateTopic",
        "required this.onReply",
        "'forum-new-topic'",
        "'forum-new-topic-title'",
        "'forum-new-topic-body'",
        "'forum-reply'",
        "'forum-reply-body'",
        "'forum-compose-error'",
        "'forum-sign-in'",
        "'forum-cancel'",
        "'forum-submit'",
        "'forum-reply-to-topic'",
        "'forum-replies-closed'",
        "'forum-read-error'",
        "'forum-retry-read'",
        "if (_error == _copySignInRequired)",
        "child: Text(_submitting ? _copyPosting : _copyCreateTopic)",
        "child: Text(_submitting ? _copyPosting : _copyPostReply)",
        "Text(_copyReplyingTo(widget.topicTitle ?? _copyTopicFallback))",
        "_readStateFailed = true",
        "_readStateTopicId = topicId",
        "void _retryMarkRead()",
    ):
        assert marker in screens, f"screens missing `{marker}`"

    # The submit gates fire in the Next composer's order: empty body, then
    # missing title, then the session gate — each before any I/O.
    new_topic = screens.split("Future<void> _submit() async {", 1)[1]
    new_topic = new_topic.split("class ForumReplyScreen", 1)[0]
    empty = new_topic.index("_copyErrorEmptyMessage")
    missing = new_topic.index("_copyErrorMissingTitle")
    signin = new_topic.index("_copySignInRequired")
    request = new_topic.index("final request = ++_request;")
    assert empty < missing < signin < request


def test_storefront_host_mounts_forum_and_keeps_admin_unmounted() -> None:
    router = read(STOREFRONT_ROUTER)
    assert "const forumPath = '/forum';" in router
    assert "const forumCategoryPath = '$forumPath/c';" in router
    assert "const forumTopicPath = '$forumPath/t';" in router
    assert "ForumRepository? forumRepository" in router
    assert "forumRepositoryProvider.overrideWithValue" in router
    assert "forumAuthenticatedProvider.overrideWithValue" in router
    assert "ref.watch(storefrontSessionProvider).asData?.value != null" in router
    assert "ForumScreen(" in router
    assert "ForumCategoryScreen(" in router
    assert "ForumTopicScreen(" in router
    assert "ForumNewTopicScreen(" in router
    assert "ForumReplyScreen(" in router
    assert "GoRoute(path: '$forumCategoryPath/:categoryId/new'" in router
    assert "GoRoute(path: '$forumTopicPath/:topicId/reply'" in router
    assert "onCreateTopic: () => context.go('$forumCategoryPath/$categoryId/new')" in router
    assert "onReply: (title) {" in router
    assert "context.go('$forumTopicPath/$topicId/reply?$query')" in router
    assert "topicTitle: state.uri.queryParameters['title']" in router
    assert "onSignIn: () => context.go(storefrontAccountSignInPath())" in router
    assert "onCreated: (topicId) => context.go('$forumTopicPath/$topicId')" in router
    assert "onBack: () => context.go(homePath)" in router
    assert router.count("StorefrontMountedSurfaceKind.forum => forumPath") == 2
    assert "StorefrontMountedSurfaceKind.forum => Icons.forum_outlined" in router
    assert "StorefrontMountedSurfaceKind.forum => 'package'" in router
    assert "if (routeSegment == 'forum')" in router
    assert "String? _forumNotificationPath(Uri uri, List<String> segments)" in router
    assert "return '$forumTopicPath/$topic';" in router
    assert "return '$forumCategoryPath/$category';" in router
    assert "if (uri.queryParameters.containsKey('reply')) return null;" in router
    context = read(STOREFRONT_CONTEXT)
    assert "storefrontForumRepositoryProvider" in context
    assert "GraphQlForumRepository(" in context
    registry = read(STOREFRONT_SURFACE_REGISTRY)
    assert "'rustok_forum' => StorefrontMountedSurfaceKind.forum" in registry
    workspace = read(WORKSPACE_PUBSPEC)
    assert "- packages/rustok_forum_mobile" in workspace

    # Forum is a storefront-only surface: the admin host keeps its operator
    # boundary and never imports the package.
    admin_router = read("rustok_mobile/apps/rustok_admin_mobile/lib/routes/app_router.dart")
    assert "forumPath" not in admin_router
    assert "ForumRepository" not in admin_router
