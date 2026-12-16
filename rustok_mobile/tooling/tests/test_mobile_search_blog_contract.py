"""Source-backed contracts for mobile Search pagination and Blog public comments."""

from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


SEARCH = "rustok_mobile/packages/rustok_search_mobile/lib/src/"
BLOG = "rustok_mobile/packages/rustok_blog_mobile/lib/src/"
COMMENTS = "rustok_mobile/packages/rustok_comments_mobile/lib/src/"
ROUTER = "rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart"
SEARCH_OWNER = "crates/modules/rustok-search/src/graphql/query.rs"
SUGGESTIONS_OWNER = "crates/modules/rustok-search/src/suggestions.rs"
SEARCH_TYPES = "crates/modules/rustok-search/src/graphql/types.rs"
BLOG_TYPES = "crates/modules/rustok-blog/src/graphql/types.rs"
BLOG_OWNER = "crates/modules/rustok-blog/src/integrations/public_comments_snapshot.rs"
BLOG_MUTATION = "crates/modules/rustok-blog/src/graphql/mutation.rs"
BLOG_RATE_LIMIT = "crates/modules/rustok-blog/src/graphql/rate_limit.rs"
NEXT_COMMENT_COMPOSER = (
    "apps/next-frontend/packages/rustok-comments/src/comment-composer.tsx"
)
NEXT_SUBMISSION_IDENTITY = (
    "apps/next-frontend/packages/rustok-comments/src/submission-identity.mjs"
)
NEXT_BLOG_COMPOSER = (
    "apps/next-frontend/packages/rustok-blog/src/components/blog-comment-composer.tsx"
)
NEXT_COMMENTS_SECTION = (
    "apps/next-frontend/packages/rustok-blog/src/components/blog-comments-section.tsx"
)
NEXT_AVAILABILITY = (
    "apps/next-frontend/packages/rustok-blog/src/utils/comments-availability.ts"
)
NEXT_POSTS_API = "apps/next-frontend/packages/rustok-blog/src/api/posts.ts"
NEXT_MESSAGES = "apps/next-frontend/messages/en.ftl"


def test_search_pagination_and_suggestions_match_the_owner_contract():
    repository = read(SEARCH + "repository.dart")
    screens = read(SEARCH + "screens.dart")
    owner = read(SEARCH_OWNER)
    suggestions = read(SUGGESTIONS_OWNER)
    assert 'total items { id entityType sourceModule title snippet url }' in repository
    assert 'text kind documentId entityType sourceModule locale url score' in repository
    assert 'utf8.encode(trimmed).length > 256' in repository
    types = read(SEARCH_TYPES)
    assert 'pub struct SearchSuggestionPayload' in types
    assert 'pub source_module: Option<String>' in types
    assert 'source_module: value.source_module' in types
    assert 'MAX_SEARCH_QUERY_LEN: usize = 256' in owner
    assert 'trimmed.len() > MAX_SEARCH_QUERY_LEN' in owner
    assert 'trimmed.chars().any(|ch| ch.is_control())' in owner
    assert 'Self::Document => "document"' in suggestions
    assert 'Self::Query => "query"' in suggestions
    assert 'final loadMore = more && !scopeChanged && _hasMore;' in screens
    assert 'final offset = loadMore ? _offset : 0;' in screens
    assert '_offset += page.items.length;' in screens
    assert '_hasMore = page.items.isNotEmpty && _offset < _total;' in screens
    assert '_search(more: _retryMore)' in screens
    assert 'if (scopeChanged) _resetResults();' in screens
    assert 'if (!loadMore) _resetResults();' in screens
    assert 'suggestion.kind == \'document\' && widget.onOpenSuggestion?.call(suggestion) == true' in screens


def test_blog_cursor_and_comment_availability_fail_closed():
    repository = read(BLOG + "repository.dart")
    screens = read(BLOG + "screens.dart")
    types = read(BLOG_TYPES)
    owner = read(BLOG_OWNER)
    assert 'availability cachedSnapshot total' in repository
    assert "payload.containsKey('nextCursor')" in repository
    assert 'cursor is! String || cursor.isEmpty || cursor.trim() != cursor' in repository
    assert "'AVAILABLE', 'DISABLED', 'READ_ONLY', 'UNAVAILABLE', 'TIMEOUT'" in repository
    assert 'pub cached_snapshot: bool' in types
    assert 'pub next_cursor: Option<String>' in types
    assert 'pub enum PublicCommentsAvailability' in owner
    assert 'cached_snapshot: false' in owner
    assert 'next != cursor && !_cursors.contains(next)' in screens
    assert 'final cursor = refresh ? null : _cursor;' in screens
    assert 'if (refresh) { _posts.clear(); _seen.clear(); _cursors.clear(); _cursor = null; }' in screens
    assert '_load(refresh: _retryRefresh)' in screens
    assert 'if (_commentsVisible(detail.commentsAvailability))' in screens
    assert 'if (!disabled)' in screens
    assert 'Comments are temporarily unavailable.' in screens
    assert 'Comments timed out. Try again.' in screens
    assert '_failedCommentsPage = page;' in screens
    assert '_load(commentsPage: _failedCommentsPage ?? _page)' in screens


def test_blog_comment_composer_matches_next_submission_semantics():
    """The write slice mirrors the Next comment composer: owner boundary,
    submission-identity journal, availability gates and verbatim copy."""
    # --- owner boundary -------------------------------------------------
    mutation = read(BLOG_MUTATION)
    for marker in (
        "async fn create_blog_comment",
        "input: GqlCreateBlogCommentInput",
        "Permission::new(Resource::Comments, Action::Create)",
        "Permission denied: comments:create required",
        "mutation_tenant_id(tenant, &auth, tenant_id)?",
        "ensure_authenticated_blog_channel_enabled",
    ):
        assert marker in mutation, f"blog mutation missing `{marker}`"
    types = read(BLOG_TYPES)
    input_block = types.split("pub struct GqlCreateBlogCommentInput", 1)[1]
    input_block = input_block.split("}", 1)[0]
    for field in (
        "pub command_id: Uuid",
        "pub locale: String",
        "pub content: RichTextDocument",
        "pub parent_comment_id: Option<Uuid>",
    ):
        assert field in input_block, f"comment input missing `{field}`"
    rate_limit = read(BLOG_RATE_LIMIT)
    assert 'Self::CreateBlogComment => "create_blog_comment"' in rate_limit

    # --- Next composer and submission identity --------------------------
    composer = read(NEXT_COMMENT_COMPOSER)
    for marker in (
        "if (!richTextDocumentHasText(document)) {",
        "setError(t('emptyError'));",
        "const payloadFingerprint = JSON.stringify(document);",
        "submissionJournal.current.commandIdFor(",
        "submissionJournal.current.acknowledge(submissionCommandId)",
        "if (!canSubmit || pendingRef.current) return;",
        "setError(cause instanceof Error ? cause.message : t('submitError'));",
        "{pending ? t('submitting') : t('submit')}",
    ):
        assert marker in composer, f"comment composer missing `{marker}`"
    identity = read(NEXT_SUBMISSION_IDENTITY)
    for marker in (
        "commandIdFor(scope, payloadFingerprint, allocate)",
        "if (this.#entries.size >= 32) return null;",
        "const key = JSON.stringify([scope, payloadFingerprint]);",
    ):
        assert marker in identity, f"submission identity missing `{marker}`"
    blog_composer = read(NEXT_BLOG_COMPOSER)
    for marker in (
        "submissionScope={`${tenantId}:${tenantSlug}:${postId}:${contentLocale}:${parentCommentId ?? 'root'}`}",
        "canSubmit={Boolean(auth?.token)}",
        "if (!auth?.token) throw new Error(t('signInRequired'));",
        ">Replying to comment<",
        "onCancelReply",
        "commandId,",
        "parentCommentId",
    ):
        assert marker in blog_composer, f"blog composer missing `{marker}`"
    section = read(NEXT_COMMENTS_SECTION)
    for marker in (
        "if (disabled) return null;",
        "{canReply && (",
        "const canReply = canReplyToBlogComments(comments.availability);",
    ):
        assert marker in section, f"comments section missing `{marker}`"
    availability = read(NEXT_AVAILABILITY)
    assert 'availability === "AVAILABLE"' in availability
    assert 'availability === "AVAILABLE" || availability === "READ_ONLY"' in availability
    posts_api = read(NEXT_POSTS_API)
    assert "mutation CreateBlogComment($tenantId: UUID!, $postId: UUID!, $input: CreateBlogCommentInput!)" in posts_api
    assert "createBlogComment(tenantId: $tenantId, postId: $postId, input: $input)" in posts_api
    assert "contentPlainText status parentCommentId createdAt updatedAt" in posts_api
    assert "parentCommentId: parentCommentId ?? null" in posts_api
    assert "commandId," in posts_api

    # --- verbatim English copy -----------------------------------------
    messages = read(NEXT_MESSAGES)
    for marker in (
        "Comments-composer-title = Join the discussion",
        "Comments-composer-editorLabel = Comment",
        "Comments-composer-hint = Write a useful, respectful comment.",
        "Comments-composer-submit = Submit comment",
        "Comments-composer-submitting = Submitting...",
        "Comments-composer-success = Your comment was submitted for moderation.",
        "Comments-composer-signInRequired = Sign in to publish a comment.",
        "Comments-composer-emptyError = Enter a comment before publishing.",
        "Comments-composer-submitError = The comment could not be submitted.",
        "Blog-comments-reply = Reply",
        "Blog-comments-totalSuffix = total comments",
    ):
        assert marker in messages, f"en.ftl comment copy missing `{marker}`"

    # --- mobile repository and screens ---------------------------------
    repository = read(BLOG + "repository.dart")
    for marker in (
        "const blogCreateCommentMutation = r'''",
        "createBlogComment(tenantId: $tenantId, postId: $postId, input: $input)",
        "id requestedLocale effectiveLocale postId authorId contentPlainText status parentCommentId createdAt updatedAt",
        "plainTextCommentDocument(content)",
        "commentDocumentHasContent(document)",
        "client.mutate(MutationOptions(",
        "Future<String> createBlogComment({",
        "A blog comment must contain text",
        "'commandId': commandId",
        "'parentCommentId': parentCommentId",
        "final blogAuthenticatedProvider = Provider<bool>((_) => false);",
    ):
        assert marker in repository, f"blog repository missing `{marker}`"
    # Comment authoring primitives belong to the Comments module.
    for moved in (
        "blogPlainTextDocument",
        "BlogCommentSubmissionJournal",
        "blogNewCommandId",
    ):
        assert moved not in repository, f"blog repository still owns `{moved}`"
    # The rich payload stays owner-owned; only the plain projection travels.
    create_document = repository.split("const blogCreateCommentMutation", 1)[1]
    create_document = create_document.split("'''", 2)[1]
    assert "content {" not in create_document
    assert "document html" not in create_document
    assert "tenantId: $tenantId" in create_document
    # Admission precedes transport inside the implementation.
    impl = repository.split("class GraphQlBlogRepository", 1)[1]
    create_body = impl.split("Future<String> createBlogComment", 1)[1]
    assert create_body.index("A blog comment must contain text") < create_body.index("_mutate(")

    screens = read(BLOG + "screens.dart")
    for marker in (
        "CommentComposer(",
        "authenticated: ref.watch(blogAuthenticatedProvider)",
        "scopeKey: '${detail.post.id}:${_replyToId ?? 'root'}'",
        "onSubmit: (submission) async {",
        "content: submission.plainText",
        "commandId: submission.commandId",
        "parentCommentId: _replyToId",
        "'blog-comment-reply-${comment.id}'",
        "_replyToId",
    ):
        assert marker in screens, f"blog screens missing `{marker}`"
    # Blog renders the thread list; the composer and its copy are Comments-owned.
    for moved in ("_copyCommentTitle", "_journal", "_submitComment"):
        assert moved not in screens, f"blog screens still own `{moved}`"

    composer = read(COMMENTS + "composer.dart")
    for marker in (
        "const commentComposerTitle = 'Join the discussion';",
        "const commentComposerEditorLabel = 'Comment';",
        "const commentComposerHint = 'Write a useful, respectful comment.';",
        "const commentComposerSubmit = 'Submit comment';",
        "const commentComposerSubmitting = 'Submitting...';",
        "const commentComposerSuccess = 'Your comment was submitted for moderation.';",
        "const commentComposerSignInRequired = 'Sign in to publish a comment.';",
        "const commentComposerEmptyError = 'Enter a comment before publishing.';",
        "const commentComposerSubmitError = 'The comment could not be submitted.';",
        "const commentComposerReplyingTo = 'Replying to comment';",
        "const commentComposerReply = 'Reply';",
        "const commentComposerCancel = 'Cancel';",
        "'comment-composer'",
        "'comment-body'",
        "'comment-submit'",
        "'comment-reply-banner'",
        "'comment-error'",
        "'comment-success'",
        "_journal",
        "jsonEncode(",
    ):
        assert marker in composer, f"comments composer missing `{marker}`"
    # Submit gates: session rendering first, then empty body, then the
    # journal/submit — mirroring the Next order before any I/O.
    submit = composer.split("Future<void> _submit() async {", 1)[1]
    empty = submit.index("commentComposerEmptyError")
    journal = submit.index("_journal.commandIdFor(")
    request = submit.index("await widget.onSubmit(")
    assert empty < journal < request

    # --- host wiring ----------------------------------------------------
    router = read(ROUTER)
    assert "blogAuthenticatedProvider.overrideWithValue(authenticated)" in router


def test_host_only_maps_unambiguous_root_relative_search_links():
    router = read(ROUTER)
    assert 'uri.hasScheme || uri.hasAuthority' in router
    assert "raw.startsWith('//')" in router
    assert 'segments.length > 2' in router
    assert 'pathSlug.trim() != selectors.single.trim()' in router
    assert 'storefrontSearchSuggestionPath' in router
    assert 'onOpenSuggestion: (suggestion) => _openSearchSuggestion(context, suggestion)' in router
    assert 'storefrontSearchQuery(state.uri)' in router
    assert 'values == null || values.length != 1' in router
