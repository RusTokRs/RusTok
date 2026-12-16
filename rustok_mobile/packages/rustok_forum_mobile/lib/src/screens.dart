// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'repository.dart';

/// Forum storefront surface: the category overview, the per-category topic
/// feed and the thread view with replies.
///
/// Copy is verbatim from the Next `Forum-*` fluent bundle
/// (`apps/next-frontend/messages/en.ftl`); the raw `body`/`content` rich
/// documents stay owner-owned — this surface renders the plain-text
/// projection the owner publishes alongside them.
///
/// Authored interactions (composer, quotes, votes, read state) are not
/// mounted here: the read path is the vertical slice, exactly like the
/// blog surface's public reads.
const _copyForumIndex = 'Forum';
const _copyDiscussions = 'Discussions';
const _copyLoading = 'Loading…';
const _copyErrorLoad = 'The forum could not be loaded right now.';
const _copyRetry = 'Try again';
const _copyTopicFeed = 'Topic feed';
const _copyLatestDiscussions = 'Latest discussions';
const _copyLatest = 'Latest';
const _copyTop = 'Top';
const _copySolved = 'Solved';
const _copySearchPlaceholder = 'Search discussions...';
const _copyClearSearch = 'Clear search';
const _copyClear = 'Clear';
const _copyPinned = 'Pinned';
const _copyLocked = 'Locked';
const _copyReplies = 'Replies';
const _copyRepliesCount = 'replies';
const _copyNoTopicsYet = 'No topics yet';
const _copyNoTopicsYetHint = 'Be the first to start a conversation in this section!';
const _copyNoMatchingDiscussions = 'No matching discussions found';
const _copyNoMatchingDiscussionsHint =
    'No topics match your current filter tab or search keyword.';
const _copyClearFilters = 'Clear filters';
const _copyLoadMoreTopics = 'Load more topics';
const _copyLoadMoreReplies = 'Load more replies';

// Write path copy (verbatim Forum-* en.ftl keys; the formatted strings
// interpolate exactly like Next's composer).
const _copyNewTopic = 'New Topic';
const _copyCreateTopic = 'Create Topic';
const _copyPostReply = 'Post Reply';
const _copyPosting = 'Posting…';
const _copyCancel = 'Cancel';
const _copySignIn = 'Sign in';
const _copyTopicTitlePlaceholder = 'Topic title...';
const _copyReplyContent = 'Reply content';
const _copyErrorEmptyMessage = 'Please enter your message before posting.';
const _copyErrorMissingTitle = 'Please provide a topic title.';
const _copySignInRequired = 'Sign in to publish in the forum.';
const _copyErrorTopicFailed = 'Failed to create topic.';
const _copyErrorReplyFailed = 'Failed to create reply.';
const _copyErrorMarkRead = 'Your read state could not be updated.';
const _copyRepliesClosed = 'New replies are not allowed in this discussion.';
const _copyReplyToTopic = 'Reply to this topic';
const _copyTopicFallback = 'Topic';

String _copyReplyingTo(String title) => 'Replying to: $title';
const _copyFilterPlaceholder = 'Filter categories or subcategories…';
const _copyNoMatchingCategories = 'No matching categories found';
const _copyNoMatchingCategoriesHint =
    'Try searching with a different term or clear the filter.';
const _copyNoSectionDescription = 'No description provided for this section.';
const _copySubcategories = 'Subcategories';
const _copyCategoryTopicsLabel = 'topics';
const _copyTotalTopics = 'Total Topics';
const _copyCategoryTotalsHint =
    'Category totals include topics and replies that may not be visible to you.';
const _copyBrowse = 'Browse';
const _copyTopicContent = 'Topic content';
const _copyTopicNotFound = 'Topic not found';
const _copyTopicNotFoundHint =
    'This discussion thread does not exist or may have been deleted.';
const _copyBackToDiscussions = 'Back to Discussions';
const _copyErrorMemberCards =
    'Member profiles could not be loaded. Discussions are still available.';
const _copyNoRepliesYet =
    'No replies yet. Be the first to join the conversation!';
const _copyStatusOpen = 'Open';
const _copyStatusClosed = 'Closed';
const _copyStatusArchived = 'Archived';
const _copyStatusPending = 'Pending';

/// Badge label for the raw topic status token the Forum owner transport
/// returns. Unknown tokens are rendered unchanged instead of being claimed
/// as a known status (same mapping as Next's `TopicStatusLabel`).
String forumStatusLabel(String status) => switch (status.toLowerCase()) {
      'open' || 'published' || 'active' || 'approved' => _copyStatusOpen,
      'closed' || 'hidden' => _copyStatusClosed,
      'archived' => _copyStatusArchived,
      'pending' || 'draft' => _copyStatusPending,
      _ => status,
    };

/// `{ $count } loaded discussion(s)` plural from `Forum-loadedThreads`.
String forumLoadedThreads(int count) =>
    count == 1 ? '$count loaded discussion' : '$count loaded discussions';

/// `Posted on { $date }` — Next formats with `Date#toLocaleDateString`
/// (en-US month/day/year).
String forumPostedOn(String isoDate) {
  final date = DateTime.tryParse(isoDate);
  final formatted = date == null ? isoDate : '${date.month}/${date.day}/${date.year}';
  return 'Posted on $formatted';
}

Color? forumAccentColor(String? raw) {
  if (raw == null) return null;
  final value = raw.trim();
  final match = RegExp(r'^#?([0-9a-fA-F]{6})$').firstMatch(value);
  if (match == null) return null;
  final rgb = int.parse(match.group(1)!, radix: 16);
  return Color(0xFF000000 | rgb);
}

String forumInitials(String displayName) {
  final letters = <String>[];
  for (final word in displayName.split(RegExp(r'\s+'))) {
    if (word.isEmpty) continue;
    letters.add(word[0].toUpperCase());
    if (letters.join().length >= 2) break;
  }
  return letters.join().substring(0, math.min(2, letters.join().length));
}

/// Category overview: the complete bounded tree with owner totals.
class ForumScreen extends ConsumerStatefulWidget {
  const ForumScreen({
    super.key,
    required this.onBack,
    required this.onOpenCategory,
  });

  final VoidCallback onBack;
  final ValueChanged<String> onOpenCategory;

  @override
  ConsumerState<ForumScreen> createState() => _ForumScreenState();
}

class _ForumScreenState extends ConsumerState<ForumScreen> {
  List<ForumCategoryGroup>? _groups;
  bool _loading = false;
  bool _failed = false;
  String _filter = '';
  int _request = 0;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _request++;
    super.dispose();
  }

  Future<void> _load() async {
    final request = ++_request;
    setState(() {
      _loading = true;
      _failed = false;
    });
    final ForumRepository repository;
    try {
      repository = ref.read(forumRepositoryProvider);
    } catch (_) {
      // A failed read never clears an already-rendered overview; the
      // first-load failure is visible because `_groups` is still null.
      if (!mounted || request != _request) return;
      setState(() {
        _loading = false;
        _failed = true;
      });
      return;
    }
    try {
      final page = await repository.fetchAllCategories();
      if (!mounted || request != _request) return;
      setState(() {
        _groups = buildForumCategoryHierarchy(page.items);
        _loading = false;
        _failed = false;
      });
    } catch (_) {
      if (!mounted || request != _request) return;
      setState(() {
        _loading = false;
        _failed = true;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    ref.listen(forumAuthenticatedProvider, (previous, next) {
      if (previous != next) _load();
    });
    final groups = _groups;
    return Scaffold(
      key: const Key('forum-categories'),
      appBar: AppBar(
        title: const Text(_copyForumIndex),
        leading: IconButton(
          icon: const Icon(Icons.arrow_back),
          onPressed: widget.onBack,
        ),
      ),
      body: () {
        if (_loading && groups == null) return _loadingBlock();
        if (_failed && groups == null) return _errorBlock();
        if (groups == null) return _loadingBlock();
        final visible = filterForumCategoryHierarchy(groups, _filter);
        return ListView(
          padding: const EdgeInsets.all(16),
          children: [
            _totalsCard(groups),
            const SizedBox(height: 12),
            TextField(
              key: const Key('forum-search'),
              onChanged: (value) => setState(() => _filter = value),
              decoration: InputDecoration(
                hintText: _copyFilterPlaceholder,
                border: const OutlineInputBorder(),
                suffixIcon: _filter.isEmpty
                    ? null
                    : IconButton(
                        key: const Key('forum-clear'),
                        tooltip: _copyClear,
                        icon: const Icon(Icons.close),
                        onPressed: () => setState(() => _filter = ''),
                      ),
              ),
            ),
            const SizedBox(height: 12),
            if (visible.isEmpty)
              _emptyBlock(
                emoji: '📁',
                titleKey: const Key('forum-empty-categories'),
                title: _copyNoMatchingCategories,
                hint: _copyNoMatchingCategoriesHint,
              )
            else
              for (final group in visible) _categoryCard(group),
          ],
        );
      }(),
    );
  }

  Widget _loadingBlock() => Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            const CircularProgressIndicator(),
            const SizedBox(height: 12),
            const Text(_copyLoading, key: Key('forum-loading')),
          ],
        ),
      );

  Widget _errorBlock() => Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            const Text(_copyErrorLoad, key: Key('forum-load-error')),
            const SizedBox(height: 8),
            TextButton(
              key: const Key('forum-retry'),
              onPressed: _load,
              child: const Text(_copyRetry),
            ),
          ],
        ),
      );

  Widget _totalsCard(List<ForumCategoryGroup> groups) {
    var subcategoryCount = 0;
    var topicTotal = 0;
    for (final group in groups) {
      subcategoryCount += group.pills.length;
      topicTotal += group.totalTopicCount;
    }
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                _chip('${groups.length} Root Categories',
                    key: const Key('forum-root-count')),
                if (subcategoryCount > 0)
                  _chip('$subcategoryCount Subcategories',
                      key: const Key('forum-sub-count')),
                _chip('$topicTotal $_copyTotalTopics',
                    key: const Key('forum-total-topics')),
              ],
            ),
            const SizedBox(height: 8),
            Text(
              _copyCategoryTotalsHint,
              key: const Key('forum-totals-hint'),
              style: Theme.of(context).textTheme.bodySmall,
            ),
          ],
        ),
      ),
    );
  }

  Widget _chip(String label, {Key? key}) => Container(
        key: key,
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
        decoration: BoxDecoration(
          color: Theme.of(context).colorScheme.primaryContainer,
          borderRadius: BorderRadius.circular(999),
        ),
        child: Text(
          label,
          style: TextStyle(
            color: Theme.of(context).colorScheme.onPrimaryContainer,
            fontWeight: FontWeight.w600,
          ),
        ),
      );

  Widget _categoryCard(ForumCategoryGroup group) {
    final category = group.category;
    final accent = forumAccentColor(category.color) ??
        Theme.of(context).colorScheme.primary;
    final iconLabel = (category.icon == null || category.icon!.isEmpty)
        ? forumInitials(category.name)
        : category.icon!;
    return Card(
      key: Key('forum-category-card-${category.id}'),
      margin: const EdgeInsets.only(bottom: 12),
      clipBehavior: Clip.antiAlias,
      child: InkWell(
        onTap: () => widget.onOpenCategory(category.id),
        child: IntrinsicHeight(
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Container(width: 6, color: accent),
              Expanded(
                child: Padding(
                  padding: const EdgeInsets.all(16),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Container(
                            width: 44,
                            height: 44,
                            alignment: Alignment.center,
                            decoration: BoxDecoration(
                              color: accent.withValues(alpha: 0.15),
                              borderRadius: BorderRadius.circular(12),
                            ),
                            child: Text(
                              iconLabel,
                              style: TextStyle(
                                color: accent,
                                fontWeight: FontWeight.bold,
                              ),
                            ),
                          ),
                          const SizedBox(width: 12),
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text(
                                  category.name,
                                  style: Theme.of(context)
                                      .textTheme
                                      .titleMedium
                                      ?.copyWith(fontWeight: FontWeight.w600),
                                ),
                                Text(
                                  '/${category.slug}',
                                  textDirection: TextDirection.ltr,
                                  style: Theme.of(context).textTheme.bodySmall,
                                ),
                              ],
                            ),
                          ),
                          TextButton(
                            key: Key('forum-browse-${category.id}'),
                            onPressed: () =>
                                widget.onOpenCategory(category.id),
                            child: const Text('$_copyBrowse →'),
                          ),
                        ],
                      ),
                      const SizedBox(height: 12),
                      Text(
                        category.description?.isNotEmpty == true
                            ? category.description!
                            : _copyNoSectionDescription,
                        style: Theme.of(context).textTheme.bodyMedium,
                      ),
                      if (group.pills.isNotEmpty) ...<Widget>[
                        const SizedBox(height: 12),
                        const Divider(height: 1),
                        const SizedBox(height: 8),
                        Text(
                          _copySubcategories,
                          style: Theme.of(context)
                              .textTheme
                              .labelSmall
                              ?.copyWith(letterSpacing: 2),
                        ),
                        const SizedBox(height: 8),
                        Wrap(
                          spacing: 8,
                          runSpacing: 8,
                          children: [
                            for (final pill in group.pills)
                              ActionChip(
                                key: Key('forum-pill-${pill.category.id}'),
                                avatar: CircleAvatar(
                                  backgroundColor: accent,
                                  radius: 4,
                                ),
                                label: Text(
                                  '${pill.displayName}  ${pill.category.topicCount}',
                                ),
                                onPressed: () =>
                                    widget.onOpenCategory(pill.category.id),
                              ),
                          ],
                        ),
                      ],
                      const SizedBox(height: 12),
                      Row(
                        children: [
                          Text(
                            '${group.totalTopicCount} $_copyCategoryTopicsLabel',
                            style: Theme.of(context).textTheme.bodySmall,
                          ),
                          const SizedBox(width: 12),
                          Text(
                            '${group.totalReplyCount} $_copyRepliesCount',
                            style: Theme.of(context).textTheme.bodySmall,
                          ),
                          const Spacer(),
                          Text(
                            'lang: ${category.effectiveLocale}',
                            textDirection: TextDirection.ltr,
                            style: Theme.of(context).textTheme.bodySmall,
                          ),
                        ],
                      ),
                    ],
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _emptyBlock({
    required String emoji,
    required Key titleKey,
    required String title,
    required String hint,
    Widget? action,
  }) =>
      Container(
        padding: const EdgeInsets.all(32),
        alignment: Alignment.center,
        decoration: BoxDecoration(
          border: Border.all(color: Theme.of(context).dividerColor),
          borderRadius: BorderRadius.circular(24),
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(emoji, style: const TextStyle(fontSize: 32)),
            const SizedBox(height: 12),
            Text(title, key: titleKey, style: Theme.of(context).textTheme.titleMedium),
            const SizedBox(height: 8),
            Text(
              hint,
              textAlign: TextAlign.center,
              style: Theme.of(context).textTheme.bodySmall,
            ),
            if (action != null) ...<Widget>[const SizedBox(height: 16), action],
          ],
        ),
      );
}

enum _ForumTab { latest, top, solved }

/// Per-category topic feed: order/solution filters, search and the cursor
/// paged audience topic list.
class ForumCategoryScreen extends ConsumerStatefulWidget {
  const ForumCategoryScreen({
    super.key,
    required this.categoryId,
    required this.onBack,
    required this.onOpenTopic,
    required this.onCreateTopic,
  });

  final String categoryId;
  final VoidCallback onBack;
  final ValueChanged<String> onOpenTopic;
  final VoidCallback onCreateTopic;

  @override
  ConsumerState<ForumCategoryScreen> createState() =>
      _ForumCategoryScreenState();
}

class _ForumCategoryScreenState extends ConsumerState<ForumCategoryScreen> {
  final List<ForumTopicItem> _topics = <ForumTopicItem>[];
  final Map<String, ForumMemberCard> _cards = <String, ForumMemberCard>{};
  String? _cursor;
  bool _loading = false;
  bool _loadingMore = false;
  bool _failed = false;
  bool _cardsFailed = false;
  _ForumTab _tab = _ForumTab.latest;
  String _search = '';
  int _request = 0;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _request++;
    super.dispose();
  }

  ForumTopicOrder get _order =>
      _tab == _ForumTab.top ? ForumTopicOrder.top : ForumTopicOrder.latest;

  Future<void> _load({bool more = false}) async {
    final request = ++_request;
    if (more) {
      setState(() => _loadingMore = true);
    } else {
      setState(() {
        _loading = true;
        _failed = false;
      });
    }
    final ForumRepository repository;
    try {
      repository = ref.read(forumRepositoryProvider);
    } catch (_) {
      if (!mounted || request != _request) return;
      setState(() {
        _loading = false;
        _loadingMore = false;
        _failed = true;
      });
      return;
    }
    try {
      final page = await repository.fetchTopics(
        categoryId: widget.categoryId,
        after: more ? _cursor : null,
        order: _order,
        solvedOnly: _tab == _ForumTab.solved,
        search: _search,
      );
      if (!mounted || request != _request) return;
      setState(() {
        if (!more) _topics.clear();
        final known = _topics.map((topic) => topic.id).toSet();
        for (final topic in page.items) {
          if (known.add(topic.id)) _topics.add(topic);
        }
        _cursor = page.nextCursor;
        _loading = false;
        _loadingMore = false;
        _failed = false;
      });
      await _loadCards(page.items);
    } catch (_) {
      if (!mounted || request != _request) return;
      setState(() {
        _loading = false;
        _loadingMore = false;
        _failed = true;
        if (!more) {
          _topics.clear();
          _cursor = null;
        }
      });
    }
  }

  Future<void> _loadCards(List<ForumTopicItem> topics) async {
    if (!mounted) return;
    if (!ref.read(forumAuthenticatedProvider)) return;
    final userIds = <String>{
      for (final topic in topics)
        if (topic.authorId != null) topic.authorId!,
    }.toList(growable: false);
    if (userIds.isEmpty) return;
    final ForumRepository repository;
    try {
      repository = ref.read(forumRepositoryProvider);
    } catch (_) {
      return;
    }
    try {
      final cards = await repository.fetchMemberCards(userIds: userIds);
      if (!mounted) return;
      setState(() {
        for (final card in cards) {
          _cards[card.userId] = card;
        }
        _cardsFailed = false;
      });
    } catch (_) {
      // Next keeps this failure soft: profiles are decoration on the feed.
      if (!mounted) return;
      setState(() => _cardsFailed = true);
    }
  }

  void _selectTab(_ForumTab tab) {
    if (tab == _tab) return;
    setState(() {
      _tab = tab;
      _topics.clear();
      _cursor = null;
    });
    _load();
  }

  void _applySearch(String value) {
    if (value == _search) return;
    setState(() {
      _search = value;
      _topics.clear();
      _cursor = null;
    });
    _load();
  }

  void _clearFilters() {
    setState(() {
      _tab = _ForumTab.latest;
      _search = '';
      _topics.clear();
      _cursor = null;
    });
    _load();
  }

  @override
  Widget build(BuildContext context) {
    ref.listen(forumAuthenticatedProvider, (previous, next) {
      if (previous != next) _load();
    });
    final filtering = _search.trim().isNotEmpty || _tab == _ForumTab.solved;
    return Scaffold(
      key: const Key('forum-topics'),
      appBar: AppBar(
        title: const Text(_copyDiscussions),
        leading: IconButton(
          icon: const Icon(Icons.arrow_back),
          onPressed: widget.onBack,
        ),
      ),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: [
          Card(
            child: Padding(
              padding: const EdgeInsets.all(16),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    _copyTopicFeed,
                    key: const Key('forum-feed-label'),
                    style: Theme.of(context)
                        .textTheme
                        .labelSmall
                        ?.copyWith(letterSpacing: 2),
                  ),
                  const SizedBox(height: 8),
                  Row(
                    children: [
                      Expanded(
                        child: Text(
                          _copyLatestDiscussions,
                          style: Theme.of(context).textTheme.titleLarge,
                        ),
                      ),
                      const SizedBox(width: 8),
                      OutlinedButton(
                        key: const Key('forum-new-topic'),
                        onPressed: widget.onCreateTopic,
                        child: const Text(_copyNewTopic),
                      ),
                      const SizedBox(width: 8),
                      Container(
                        key: const Key('forum-loaded-count'),
                        padding: const EdgeInsets.symmetric(
                            horizontal: 12, vertical: 6),
                        decoration: BoxDecoration(
                          border: Border.all(
                              color: Theme.of(context).dividerColor),
                          borderRadius: BorderRadius.circular(999),
                        ),
                        child: Text(
                          forumLoadedThreads(_topics.length),
                          style: Theme.of(context).textTheme.bodySmall,
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 12),
                  Wrap(
                    spacing: 8,
                    children: [
                      ChoiceChip(
                        key: const Key('forum-tab-latest'),
                        label: const Text(_copyLatest),
                        selected: _tab == _ForumTab.latest,
                        onSelected: (_) => _selectTab(_ForumTab.latest),
                      ),
                      ChoiceChip(
                        key: const Key('forum-tab-top'),
                        label: const Text(_copyTop),
                        selected: _tab == _ForumTab.top,
                        onSelected: (_) => _selectTab(_ForumTab.top),
                      ),
                      ChoiceChip(
                        key: const Key('forum-tab-solved'),
                        label: const Text(_copySolved),
                        selected: _tab == _ForumTab.solved,
                        onSelected: (_) => _selectTab(_ForumTab.solved),
                      ),
                    ],
                  ),
                  const SizedBox(height: 12),
                  TextField(
                    key: const Key('forum-search'),
                    onChanged: _applySearch,
                    decoration: InputDecoration(
                      hintText: _copySearchPlaceholder,
                      border: const OutlineInputBorder(),
                      suffixIcon: _search.isEmpty
                          ? null
                          : IconButton(
                              key: const Key('forum-clear-search'),
                              tooltip: _copyClearSearch,
                              icon: const Icon(Icons.close),
                              onPressed: () => _applySearch(''),
                            ),
                    ),
                  ),
                ],
              ),
            ),
          ),
          const SizedBox(height: 12),
          if (_cardsFailed)
            Padding(
              padding: const EdgeInsets.only(bottom: 12),
              child: Text(
                _copyErrorMemberCards,
                key: const Key('forum-cards-error'),
                style: Theme.of(context).textTheme.bodySmall,
              ),
            ),
          if (_loading && _topics.isEmpty)
            const Center(
              child: Padding(
                padding: EdgeInsets.all(24),
                child: Text(_copyLoading, key: Key('forum-loading')),
              ),
            )
          else if (_failed && _topics.isEmpty)
            Center(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  const Text(_copyErrorLoad, key: Key('forum-load-error')),
                  const SizedBox(height: 8),
                  TextButton(
                    key: const Key('forum-retry'),
                    onPressed: _load,
                    child: const Text(_copyRetry),
                  ),
                ],
              ),
            )
          else if (_topics.isEmpty && filtering)
            _emptyBlock(
              emoji: '🔎',
              titleKey: const Key('forum-no-matching'),
              title: _copyNoMatchingDiscussions,
              hint: _copyNoMatchingDiscussionsHint,
              action: TextButton(
                key: const Key('forum-clear-filters'),
                onPressed: _clearFilters,
                child: const Text(_copyClearFilters),
              ),
            )
          else if (_topics.isEmpty)
            _emptyBlock(
              emoji: '💬',
              titleKey: const Key('forum-empty-topics'),
              title: _copyNoTopicsYet,
              hint: _copyNoTopicsYetHint,
            )
          else ...<Widget>[
            for (final topic in _topics) _topicCard(topic),
            if (_cursor != null)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: SizedBox(
                  width: double.infinity,
                  child: OutlinedButton(
                    key: const Key('forum-load-more-topics'),
                    onPressed: _loadingMore ? null : () => _load(more: true),
                    child: Text(
                      _loadingMore ? _copyLoading : _copyLoadMoreTopics,
                    ),
                  ),
                ),
              ),
          ],
        ],
      ),
    );
  }

  Widget _topicCard(ForumTopicItem topic) {
    return Card(
      key: Key('forum-topic-card-${topic.id}'),
      margin: const EdgeInsets.only(bottom: 12),
      child: InkWell(
        onTap: () => widget.onOpenTopic(topic.id),
        child: Padding(
          padding: const EdgeInsets.all(16),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Wrap(
                      spacing: 6,
                      runSpacing: 6,
                      children: [
                        _pill(
                          forumStatusLabel(topic.status),
                          key: const Key('forum-status-pill'),
                        ),
                        _pill(
                          topic.effectiveLocale,
                          key: Key('forum-locale-${topic.id}'),
                          ltr: true,
                        ),
                        if (topic.solutionReplyId != null)
                          _pill(
                            _copySolved,
                            key: Key('forum-solved-${topic.id}'),
                            color: Colors.green,
                          ),
                        if (topic.isPinned)
                          _pill(
                            _copyPinned,
                            key: Key('forum-pinned-${topic.id}'),
                            color: Colors.amber,
                          ),
                        if (topic.isLocked)
                          _pill(
                            _copyLocked,
                            key: Key('forum-locked-${topic.id}'),
                            color: Colors.red,
                          ),
                        if (topic.voteScore != null && topic.voteScore! > 0)
                          _pill(
                            '▲ ${topic.voteScore}',
                            key: Key('forum-votes-${topic.id}'),
                          ),
                      ],
                    ),
                    const SizedBox(height: 10),
                    Text(
                      topic.title,
                      style: Theme.of(context)
                          .textTheme
                          .titleMedium
                          ?.copyWith(fontWeight: FontWeight.w600),
                    ),
                    const SizedBox(height: 4),
                    Text(
                      't/${topic.slug}',
                      textDirection: TextDirection.ltr,
                      style: Theme.of(context).textTheme.bodySmall,
                    ),
                    const SizedBox(height: 8),
                    _AuthorBadge(card: _cards[topic.authorId]),
                  ],
                ),
              ),
              const SizedBox(width: 12),
              Column(
                children: [
                  Text(
                    _copyReplies,
                    style: Theme.of(context)
                        .textTheme
                        .labelSmall
                        ?.copyWith(letterSpacing: 2),
                  ),
                  const SizedBox(height: 4),
                  Text(
                    '${topic.replyCount}',
                    style: Theme.of(context)
                        .textTheme
                        .headlineSmall
                        ?.copyWith(fontWeight: FontWeight.w700),
                  ),
                ],
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _pill(String label, {Key? key, bool ltr = false, Color? color}) {
    final scheme = Theme.of(context).colorScheme;
    final foreground = color ?? scheme.onSurfaceVariant;
    return Container(
      key: key,
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
      decoration: BoxDecoration(
        color: color?.withValues(alpha: 0.15) ?? scheme.surfaceContainerHighest,
        borderRadius: BorderRadius.circular(999),
      ),
      child: Text(
        label,
        textDirection: ltr ? TextDirection.ltr : null,
        style: TextStyle(
          fontSize: 12,
          fontWeight: FontWeight.w600,
          color: color == null ? foreground : color,
        ),
      ),
    );
  }

  Widget _emptyBlock({
    required String emoji,
    required Key titleKey,
    required String title,
    required String hint,
    Widget? action,
  }) =>
      Container(
        padding: const EdgeInsets.all(32),
        alignment: Alignment.center,
        decoration: BoxDecoration(
          border: Border.all(color: Theme.of(context).dividerColor),
          borderRadius: BorderRadius.circular(24),
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(emoji, style: const TextStyle(fontSize: 32)),
            const SizedBox(height: 12),
            Text(title, key: titleKey, style: Theme.of(context).textTheme.titleMedium),
            const SizedBox(height: 8),
            Text(
              hint,
              textAlign: TextAlign.center,
              style: Theme.of(context).textTheme.bodySmall,
            ),
            if (action != null) ...<Widget>[const SizedBox(height: 16), action],
          ],
        ),
      );
}

/// Thread view: the opening post plus the cursor paged reply list, both in
/// the owner's plain-text projection.
/// Create-topic composer: title plus a plain-text body posted through the
/// repository's `from_plain_text` admission. Validation, the session gate and
/// the failure copy follow the Next `composer.tsx` submit order: empty body →
/// missing title → sign-in.
class ForumNewTopicScreen extends ConsumerStatefulWidget {
  const ForumNewTopicScreen({
    super.key,
    required this.categoryId,
    required this.onBack,
    required this.onSignIn,
    required this.onCreated,
  });

  final String categoryId;
  final VoidCallback onBack;
  final VoidCallback onSignIn;
  final ValueChanged<String> onCreated;

  @override
  ConsumerState<ForumNewTopicScreen> createState() =>
      _ForumNewTopicScreenState();
}

class _ForumNewTopicScreenState extends ConsumerState<ForumNewTopicScreen> {
  final _titleController = TextEditingController();
  final _bodyController = TextEditingController();
  bool _submitting = false;
  String? _error;
  int _request = 0;

  @override
  void dispose() {
    _request++;
    _titleController.dispose();
    _bodyController.dispose();
    super.dispose();
  }

  Future<void> _submit() async {
    if (_submitting) return;
    final body = _bodyController.text;
    if ((forumPlainTextDocument(body)['content'] as List<Object?>).isEmpty) {
      setState(() => _error = _copyErrorEmptyMessage);
      return;
    }
    if (_titleController.text.trim().isEmpty) {
      setState(() => _error = _copyErrorMissingTitle);
      return;
    }
    if (!ref.read(forumAuthenticatedProvider)) {
      setState(() => _error = _copySignInRequired);
      return;
    }
    final request = ++_request;
    setState(() {
      _submitting = true;
      _error = null;
    });
    final ForumRepository repository;
    try {
      repository = ref.read(forumRepositoryProvider);
    } catch (_) {
      if (!mounted || request != _request) return;
      setState(() {
        _submitting = false;
        _error = _copyErrorTopicFailed;
      });
      return;
    }
    try {
      final topicId = await repository.createForumTopic(
        categoryId: widget.categoryId,
        title: _titleController.text,
        body: body,
      );
      if (!mounted || request != _request) return;
      setState(() => _submitting = false);
      widget.onCreated(topicId);
    } catch (_) {
      if (!mounted || request != _request) return;
      setState(() {
        _submitting = false;
        _error = _copyErrorTopicFailed;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      key: const Key('forum-new-topic'),
      appBar: AppBar(
        title: const Text(_copyNewTopic),
        leading: BackButton(onPressed: widget.onBack),
      ),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: [
          TextField(
            key: const Key('forum-new-topic-title'),
            controller: _titleController,
            decoration: const InputDecoration(
              hintText: _copyTopicTitlePlaceholder,
              border: OutlineInputBorder(),
            ),
          ),
          const SizedBox(height: 16),
          Text(
            _copyTopicContent,
            key: const Key('forum-body-label'),
            style: Theme.of(context)
                .textTheme
                .labelSmall
                ?.copyWith(letterSpacing: 2),
          ),
          const SizedBox(height: 8),
          TextField(
            key: const Key('forum-new-topic-body'),
            controller: _bodyController,
            maxLines: 10,
            minLines: 5,
            decoration: const InputDecoration(border: OutlineInputBorder()),
          ),
          const SizedBox(height: 16),
          if (_error != null) ...[
            Text(
              _error!,
              key: const Key('forum-compose-error'),
              style: Theme.of(context).textTheme.bodyMedium,
            ),
            if (_error == _copySignInRequired)
              TextButton(
                key: const Key('forum-sign-in'),
                onPressed: widget.onSignIn,
                child: const Text(_copySignIn),
              ),
            const SizedBox(height: 8),
          ],
          Row(
            children: [
              TextButton(
                key: const Key('forum-cancel'),
                onPressed: widget.onBack,
                child: const Text(_copyCancel),
              ),
              const Spacer(),
              FilledButton(
                key: const Key('forum-submit'),
                onPressed: _submitting ? null : _submit,
                child: Text(_submitting ? _copyPosting : _copyCreateTopic),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

/// Reply composer: a plain-text body posted under the open topic. The header
/// mirrors the Next composer's `Replying to: <title>` line.
class ForumReplyScreen extends ConsumerStatefulWidget {
  const ForumReplyScreen({
    super.key,
    required this.topicId,
    this.topicTitle,
    required this.onBack,
    required this.onSignIn,
    required this.onCreated,
  });

  final String topicId;
  final String? topicTitle;
  final VoidCallback onBack;
  final VoidCallback onSignIn;
  final ValueChanged<String> onCreated;

  @override
  ConsumerState<ForumReplyScreen> createState() => _ForumReplyScreenState();
}

class _ForumReplyScreenState extends ConsumerState<ForumReplyScreen> {
  final _bodyController = TextEditingController();
  bool _submitting = false;
  String? _error;
  int _request = 0;

  @override
  void dispose() {
    _request++;
    _bodyController.dispose();
    super.dispose();
  }

  Future<void> _submit() async {
    if (_submitting) return;
    final content = _bodyController.text;
    if ((forumPlainTextDocument(content)['content'] as List<Object?>).isEmpty) {
      setState(() => _error = _copyErrorEmptyMessage);
      return;
    }
    if (!ref.read(forumAuthenticatedProvider)) {
      setState(() => _error = _copySignInRequired);
      return;
    }
    final request = ++_request;
    setState(() {
      _submitting = true;
      _error = null;
    });
    final ForumRepository repository;
    try {
      repository = ref.read(forumRepositoryProvider);
    } catch (_) {
      if (!mounted || request != _request) return;
      setState(() {
        _submitting = false;
        _error = _copyErrorReplyFailed;
      });
      return;
    }
    try {
      await repository.createForumReply(
        topicId: widget.topicId,
        content: content,
      );
      if (!mounted || request != _request) return;
      setState(() => _submitting = false);
      widget.onCreated(widget.topicId);
    } catch (_) {
      if (!mounted || request != _request) return;
      setState(() {
        _submitting = false;
        _error = _copyErrorReplyFailed;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      key: const Key('forum-reply'),
      appBar: AppBar(
        title: Text(_copyReplyingTo(widget.topicTitle ?? _copyTopicFallback)),
        leading: BackButton(onPressed: widget.onBack),
      ),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: [
          Text(
            _copyReplyContent,
            key: const Key('forum-reply-label'),
            style: Theme.of(context)
                .textTheme
                .labelSmall
                ?.copyWith(letterSpacing: 2),
          ),
          const SizedBox(height: 8),
          TextField(
            key: const Key('forum-reply-body'),
            controller: _bodyController,
            maxLines: 10,
            minLines: 5,
            decoration: const InputDecoration(border: OutlineInputBorder()),
          ),
          const SizedBox(height: 16),
          if (_error != null) ...[
            Text(
              _error!,
              key: const Key('forum-compose-error'),
              style: Theme.of(context).textTheme.bodyMedium,
            ),
            if (_error == _copySignInRequired)
              TextButton(
                key: const Key('forum-sign-in'),
                onPressed: widget.onSignIn,
                child: const Text(_copySignIn),
              ),
            const SizedBox(height: 8),
          ],
          Row(
            children: [
              TextButton(
                key: const Key('forum-cancel'),
                onPressed: widget.onBack,
                child: const Text(_copyCancel),
              ),
              const Spacer(),
              FilledButton(
                key: const Key('forum-submit'),
                onPressed: _submitting ? null : _submit,
                child: Text(_submitting ? _copyPosting : _copyPostReply),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

class ForumTopicScreen extends ConsumerStatefulWidget {
  const ForumTopicScreen({
    super.key,
    required this.topicId,
    required this.onBack,
    required this.onReply,
  });

  final String topicId;
  final VoidCallback onBack;

  /// Opens the reply composer with the OP title (the web composer shows
  /// `Replying to: <title>`); the host owns the navigation.
  final ValueChanged<String> onReply;

  @override
  ConsumerState<ForumTopicScreen> createState() => _ForumTopicScreenState();
}

class _ForumTopicScreenState extends ConsumerState<ForumTopicScreen> {
  ForumTopic? _topic;
  final List<ForumReply> _replies = <ForumReply>[];
  final Map<String, ForumMemberCard> _cards = <String, ForumMemberCard>{};
  String? _cursor;
  bool _loading = false;
  bool _loadingMore = false;
  bool _failed = false;
  bool _notFound = false;
  bool _cardsFailed = false;
  int _request = 0;

  /// Read-receipt bookkeeping, ported from the Next `markTopicRead` effect:
  /// one attempt per opened topic, and a failed attempt is only repeated by
  /// an explicit retry.
  String? _readStateTopicId;
  bool _readStateFailed = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _request++;
    super.dispose();
  }

  /// Marks the opened topic read when a session exists; a failure surfaces
  /// as a retryable line instead of failing the thread.
  Future<void> _markTopicRead(String topicId, {bool retry = false}) async {
    if (!mounted) return;
    if (!ref.read(forumAuthenticatedProvider)) return;
    if (_readStateTopicId == topicId) {
      if (!retry || !_readStateFailed) return;
    }
    _readStateTopicId = topicId;
    final ForumRepository repository;
    try {
      repository = ref.read(forumRepositoryProvider);
    } catch (_) {
      return;
    }
    try {
      await repository.markTopicRead(topicId: topicId);
      if (!mounted) return;
      setState(() => _readStateFailed = false);
    } catch (_) {
      if (!mounted) return;
      setState(() => _readStateFailed = true);
    }
  }

  void _retryMarkRead() {
    final id = _topic?.id;
    if (id == null) return;
    _markTopicRead(id, retry: true);
  }

  Future<void> _load({bool more = false}) async {
    final request = ++_request;
    if (more) {
      setState(() => _loadingMore = true);
    } else {
      setState(() {
        _loading = true;
        _failed = false;
        _notFound = false;
      });
    }
    final ForumRepository repository;
    try {
      repository = ref.read(forumRepositoryProvider);
    } catch (_) {
      if (!mounted || request != _request) return;
      setState(() {
        _loading = false;
        _loadingMore = false;
        _failed = true;
      });
      return;
    }
    try {
      if (!more) {
        final topic = await repository.fetchTopic(id: widget.topicId);
        if (!mounted || request != _request) return;
        if (topic == null) {
          setState(() {
            _loading = false;
            _notFound = true;
            _topic = null;
            _replies.clear();
            _cursor = null;
          });
          return;
        }
        setState(() {
          _topic = topic;
          _replies.clear();
          _cursor = null;
        });
      }
      final topicId = _topic?.id;
      if (topicId == null) return;
      final page = await repository.fetchReplies(
        topicId: topicId,
        after: more ? _cursor : null,
      );
      if (!mounted || request != _request) return;
      setState(() {
        if (!more) _replies.clear();
        final known = _replies.map((reply) => reply.id).toSet();
        for (final reply in page.items) {
          if (known.add(reply.id)) _replies.add(reply);
        }
        _cursor = page.nextCursor;
        _loading = false;
        _loadingMore = false;
        _failed = false;
      });
      await _loadCards();
      await _markTopicRead(topicId);
    } catch (_) {
      if (!mounted || request != _request) return;
      setState(() {
        _loading = false;
        _loadingMore = false;
        _failed = true;
        if (!more) {
          _topic = null;
          _replies.clear();
          _cursor = null;
        }
      });
    }
  }

  Future<void> _loadCards() async {
    if (!mounted) return;
    if (!ref.read(forumAuthenticatedProvider)) return;
    final userIds = <String>{
      if (_topic?.authorId != null) _topic!.authorId!,
      for (final reply in _replies)
        if (reply.authorId != null) reply.authorId!,
    }.toList(growable: false);
    if (userIds.isEmpty) return;
    final ForumRepository repository;
    try {
      repository = ref.read(forumRepositoryProvider);
    } catch (_) {
      return;
    }
    try {
      final cards = await repository.fetchMemberCards(userIds: userIds);
      if (!mounted) return;
      setState(() {
        for (final card in cards) {
          _cards[card.userId] = card;
        }
        _cardsFailed = false;
      });
    } catch (_) {
      // Next keeps this failure soft: profiles are decoration on the thread.
      if (!mounted) return;
      setState(() => _cardsFailed = true);
    }
  }

  @override
  Widget build(BuildContext context) {
    ref.listen(forumAuthenticatedProvider, (previous, next) {
      if (previous != next) _load();
    });
    final topic = _topic;
    return Scaffold(
      key: const Key('forum-topic'),
      appBar: AppBar(
        title: const Text(_copyDiscussions),
        leading: IconButton(
          icon: const Icon(Icons.arrow_back),
          onPressed: widget.onBack,
        ),
      ),
      body: () {
        if (_loading && topic == null) {
          return const Center(
            child: Padding(
              padding: EdgeInsets.all(24),
              child: Text(_copyLoading, key: Key('forum-loading')),
            ),
          );
        }
        if (_notFound) {
          return Center(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                const Text(_copyTopicNotFound, key: Key('forum-not-found')),
                const SizedBox(height: 8),
                Text(
                  _copyTopicNotFoundHint,
                  textAlign: TextAlign.center,
                  style: Theme.of(context).textTheme.bodySmall,
                ),
                const SizedBox(height: 16),
                TextButton(
                  key: const Key('forum-back-to-discussions'),
                  onPressed: widget.onBack,
                  child: const Text(_copyBackToDiscussions),
                ),
              ],
            ),
          );
        }
        if (_failed && topic == null) {
          return Center(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                const Text(_copyErrorLoad, key: Key('forum-load-error')),
                const SizedBox(height: 8),
                TextButton(
                  key: const Key('forum-retry'),
                  onPressed: _load,
                  child: const Text(_copyRetry),
                ),
              ],
            ),
          );
        }
        if (topic == null) {
          return const Center(
            child: Padding(
              padding: EdgeInsets.all(24),
              child: Text(_copyLoading, key: Key('forum-loading')),
            ),
          );
        }
        return ListView(
          padding: const EdgeInsets.all(16),
          children: [
            Wrap(
              spacing: 6,
              runSpacing: 6,
              children: [
                _pill(
                  forumStatusLabel(topic.status),
                  key: const Key('forum-status-pill'),
                ),
                _pill(
                  topic.effectiveLocale,
                  key: Key('forum-locale-${topic.id}'),
                  ltr: true,
                ),
                if (topic.isPinned)
                  _pill(_copyPinned,
                      key: Key('forum-pinned-${topic.id}'), color: Colors.amber),
                if (topic.isLocked)
                  _pill(_copyLocked,
                      key: Key('forum-locked-${topic.id}'), color: Colors.red),
              ],
            ),
            const SizedBox(height: 12),
            Text(
              topic.title,
              key: const Key('forum-title'),
              style: Theme.of(context)
                  .textTheme
                  .headlineSmall
                  ?.copyWith(fontWeight: FontWeight.w700),
            ),
            const SizedBox(height: 12),
            Row(
              children: [
                _AuthorBadge(card: _cards[topic.authorId]),
                const SizedBox(width: 8),
                Expanded(
                  child: Text(
                    forumPostedOn(topic.createdAt),
                    key: const Key('forum-posted-on'),
                    style: Theme.of(context).textTheme.bodySmall,
                  ),
                ),
                Text('${topic.replyCount} ',
                    style: Theme.of(context)
                        .textTheme
                        .titleSmall
                        ?.copyWith(fontWeight: FontWeight.w700)),
                Text(
                  _copyRepliesCount,
                  style: Theme.of(context).textTheme.bodySmall,
                ),
              ],
            ),
            const SizedBox(height: 16),
            Card(
              child: Padding(
                padding: const EdgeInsets.all(16),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      _copyTopicContent,
                      key: const Key('forum-topic-content-label'),
                      style: Theme.of(context)
                          .textTheme
                          .labelSmall
                          ?.copyWith(letterSpacing: 2),
                    ),
                    const SizedBox(height: 8),
                    Text(
                      topic.bodyPlainText,
                      key: const Key('forum-topic-body'),
                    ),
                    const SizedBox(height: 16),
                    const Divider(height: 1),
                    const SizedBox(height: 12),
                    Row(
                      children: [
                        Container(
                          key: const Key('forum-op-badge'),
                          padding: const EdgeInsets.symmetric(
                              horizontal: 10, vertical: 4),
                          decoration: BoxDecoration(
                            color: Theme.of(context)
                                .colorScheme
                                .surfaceContainerHighest,
                            borderRadius: BorderRadius.circular(8),
                          ),
                          child:
                              const Text('#1 OP', textDirection: TextDirection.ltr),
                        ),
                        const Spacer(),
                        if (forumCanReplyToTopic(topic.status, topic.isLocked))
                          TextButton(
                            key: const Key('forum-reply-to-topic'),
                            onPressed: () => widget.onReply(topic.title),
                            child: const Text(_copyReplyToTopic),
                          ),
                      ],
                    ),
                    if (!forumCanReplyToTopic(topic.status, topic.isLocked))
                      Padding(
                        padding: const EdgeInsets.only(top: 8),
                        child: Text(
                          _copyRepliesClosed,
                          key: const Key('forum-replies-closed'),
                          style: Theme.of(context).textTheme.bodySmall,
                        ),
                      ),
                  ],
                ),
              ),
            ),
            const SizedBox(height: 16),
            Row(
              children: [
                Text(
                  _copyReplies,
                  key: const Key('forum-replies-heading'),
                  style: Theme.of(context).textTheme.titleMedium,
                ),
                const SizedBox(width: 6),
                Text(
                  '(${topic.replyCount})',
                  style: Theme.of(context).textTheme.titleMedium,
                ),
              ],
            ),
            const SizedBox(height: 12),
            if (_cardsFailed)
              Padding(
                padding: const EdgeInsets.only(bottom: 12),
                child: Text(
                  _copyErrorMemberCards,
                  key: const Key('forum-cards-error'),
                  style: Theme.of(context).textTheme.bodySmall,
                ),
              ),
            if (_readStateFailed)
              Padding(
                padding: const EdgeInsets.only(bottom: 12),
                child: Row(
                  children: [
                    Expanded(
                      child: Text(
                        _copyErrorMarkRead,
                        key: const Key('forum-read-error'),
                        style: Theme.of(context).textTheme.bodySmall,
                      ),
                    ),
                    TextButton(
                      key: const Key('forum-retry-read'),
                      onPressed: _retryMarkRead,
                      child: const Text(_copyRetry),
                    ),
                  ],
                ),
              ),
            if (_replies.isEmpty && !_loadingMore)
              Container(
                key: const Key('forum-replies-empty'),
                padding: const EdgeInsets.all(24),
                alignment: Alignment.center,
                decoration: BoxDecoration(
                  border: Border.all(color: Theme.of(context).dividerColor),
                  borderRadius: BorderRadius.circular(24),
                ),
                child: Text(
                  _copyNoRepliesYet,
                  textAlign: TextAlign.center,
                  style: Theme.of(context).textTheme.bodySmall,
                ),
              )
            else
              for (final reply in _replies) _replyTile(reply),
            if (_cursor != null)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: SizedBox(
                  width: double.infinity,
                  child: OutlinedButton(
                    key: const Key('forum-load-more-replies'),
                    onPressed: _loadingMore ? null : () => _load(more: true),
                    child: Text(
                      _loadingMore ? _copyLoading : _copyLoadMoreReplies,
                    ),
                  ),
                ),
              ),
          ],
        );
      }(),
    );
  }

  Widget _replyTile(ForumReply reply) {
    return Card(
      key: Key('forum-reply-${reply.id}'),
      margin: const EdgeInsets.only(bottom: 12),
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                _AuthorBadge(card: _cards[reply.authorId]),
                const SizedBox(width: 8),
                Expanded(
                  child: Text(
                    forumPostedOn(reply.createdAt),
                    style: Theme.of(context).textTheme.bodySmall,
                  ),
                ),
              ],
            ),
            const SizedBox(height: 8),
            Text(
              reply.contentPlainText,
              key: Key('forum-reply-content-${reply.id}'),
            ),
          ],
        ),
      ),
    );
  }

  Widget _pill(String label, {Key? key, bool ltr = false, Color? color}) {
    final scheme = Theme.of(context).colorScheme;
    return Container(
      key: key,
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
      decoration: BoxDecoration(
        color: color?.withValues(alpha: 0.15) ?? scheme.surfaceContainerHighest,
        borderRadius: BorderRadius.circular(999),
      ),
      child: Text(
        label,
        textDirection: ltr ? TextDirection.ltr : null,
        style: TextStyle(
          fontSize: 12,
          fontWeight: FontWeight.w600,
          color: color ?? scheme.onSurfaceVariant,
        ),
      ),
    );
  }
}

/// Author chip: displayName + handle + forum stats. Absent card renders
/// nothing — the owner transport may not resolve a profile, and Next's
/// `AuthorBadge` hides exactly the same way.
class _AuthorBadge extends StatelessWidget {
  const _AuthorBadge({this.card});

  final ForumMemberCard? card;

  @override
  Widget build(BuildContext context) {
    final card = this.card;
    if (card == null) return const SizedBox.shrink();
    final profile = card.profile;
    final displayName =
        profile.displayName.isEmpty ? profile.handle : profile.displayName;
    final stats = card.forumStats;
    return Container(
      key: Key('forum-author-badge-${card.userId}'),
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
      decoration: BoxDecoration(
        color: Theme.of(context).colorScheme.surfaceContainerHighest,
        borderRadius: BorderRadius.circular(12),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          CircleAvatar(
            radius: 14,
            backgroundColor:
                Theme.of(context).colorScheme.primary.withValues(alpha: 0.15),
            child: Text(
              forumInitials(displayName),
              style: TextStyle(
                fontSize: 11,
                fontWeight: FontWeight.bold,
                color: Theme.of(context).colorScheme.primary,
              ),
            ),
          ),
          const SizedBox(width: 8),
          Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Flexible(
                    child: Text(
                      displayName,
                      overflow: TextOverflow.ellipsis,
                      style: const TextStyle(
                          fontSize: 12, fontWeight: FontWeight.w600),
                    ),
                  ),
                  const SizedBox(width: 6),
                  Text(
                    '@${profile.handle}',
                    textDirection: TextDirection.ltr,
                    style: Theme.of(context).textTheme.bodySmall,
                  ),
                ],
              ),
              Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(
                    '${stats.topicCount} topics',
                    style: Theme.of(context).textTheme.labelSmall,
                  ),
                  Text(' • ', style: Theme.of(context).textTheme.labelSmall),
                  Text(
                    '${stats.replyCount} replies',
                    style: Theme.of(context).textTheme.labelSmall,
                  ),
                  if (stats.solutionCount > 0) ...<Widget>[
                    Text(' • ', style: Theme.of(context).textTheme.labelSmall),
                    Text(
                      '${stats.solutionCount} solutions',
                      style: Theme.of(context)
                          .textTheme
                          .labelSmall
                          ?.copyWith(color: Colors.green),
                    ),
                  ],
                ],
              ),
            ],
          ),
        ],
      ),
    );
  }
}
