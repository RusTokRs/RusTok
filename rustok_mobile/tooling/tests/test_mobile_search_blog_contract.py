"""Source-backed contracts for mobile Search pagination and Blog public comments."""

from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


SEARCH = "rustok_mobile/packages/rustok_search_mobile/lib/src/"
BLOG = "rustok_mobile/packages/rustok_blog_mobile/lib/src/"
ROUTER = "rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart"
SEARCH_OWNER = "crates/modules/rustok-search/src/graphql/query.rs"
SUGGESTIONS_OWNER = "crates/modules/rustok-search/src/suggestions.rs"
SEARCH_TYPES = "crates/modules/rustok-search/src/graphql/types.rs"
BLOG_TYPES = "crates/modules/rustok-blog/src/graphql/types.rs"
BLOG_OWNER = "crates/modules/rustok-blog/src/integrations/public_comments_snapshot.rs"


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
