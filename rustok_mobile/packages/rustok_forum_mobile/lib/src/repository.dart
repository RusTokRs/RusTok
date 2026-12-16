// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

/// Forum storefront reads and writes: the bounded category tree, the audience
/// topic feed, thread detail with replies, author member cards, plus the
/// composer mutations (create topic/reply) and the read-receipt mark.
///
/// The package mirrors the Next.js `@rustok/forum-frontend` client
/// semantics (`api/forum.ts` + `api/category-pages.ts`):
///
/// - Categories are collected page by page under the owner's bounds
///   (100 per page, 2048 total) with total-stability, completeness and
///   duplicate checks; a drifting or malformed page fails the read.
/// - A `null` connection/list root is a legitimate "nothing here" result;
///   a partial GraphQL response with errors is a failed read, never an
///   empty forum.
/// - `forumStorefrontAudienceTopic` returning `null` means the topic is
///   not visible to this audience; it is not an error.
/// - Topic bodies travel as `bodyPlainText`/`contentPlainText`: the
///   mobile host renders the plain-text projection (the blog surface does
///   the same) and never selects the rich `document`/`html` payloads.
/// - Member cards require the storefront session (the owner demands
///   `forum_topics:read`); the host gates that read through
///   [forumAuthenticatedProvider] exactly like Next's `if (!token) return`.
/// - Writes admit plain text only: bodies go through
///   [forumPlainTextDocument] (the `from_plain_text` port) and an empty
///   title/body fails before any request; the session gate lives on the
///   screens, mirroring the Next composer's validation order.
library;

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:graphql/client.dart';

const forumCategoriesQuery = r'''
  query ForumCategories($locale: String, $pagination: PaginationInput) {
    forumStorefrontCategories(locale: $locale, pagination: $pagination) {
      pageInfo { totalCount }
      items { id effectiveLocale name slug description icon color parentId topicCount replyCount }
    }
  }
''';

const forumTopicsQuery = r'''
  query ForumTopics($categoryId: UUID, $locale: String, $after: String, $perPage: Int, $search: String, $order: ForumTopicListOrder, $solvedOnly: Boolean!) {
    forumStorefrontAudienceTopics(categoryId: $categoryId, locale: $locale, after: $after, perPage: $perPage, search: $search, order: $order, solvedOnly: $solvedOnly) {
      nextCursor
      items { id effectiveLocale categoryId authorId title slug status isPinned isLocked replyCount createdAt solutionReplyId voteScore }
    }
  }
''';

const forumTopicQuery = r'''
  query ForumTopic($id: UUID!, $locale: String) {
    forumStorefrontAudienceTopic(id: $id, locale: $locale) {
      id effectiveLocale categoryId authorId title slug
      bodyPlainText status tags isPinned isLocked replyCount createdAt updatedAt
    }
  }
''';

const forumRepliesQuery = r'''
  query ForumReplies($topicId: UUID!, $locale: String, $after: String, $perPage: Int) {
    forumStorefrontReplies(topicId: $topicId, locale: $locale, after: $after, perPage: $perPage) {
      nextCursor
      items { id effectiveLocale topicId authorId contentPlainText status parentReplyId createdAt updatedAt }
    }
  }
''';

const forumMemberCardsQuery = r'''
  query ForumMemberCards($userIds: [UUID!]!, $locale: String) {
    forumMemberCards(userIds: $userIds, locale: $locale) {
      userId
      profile { userId handle displayName tags avatarMediaId preferredLocale }
      forumStats { topicCount replyCount solutionCount }
    }
  }
''';

/// Write path: create a topic and return its navigation id. The selection
/// mirrors the Next `CREATE_TOPIC_MUTATION` (`ForumTopicListItem` shape).
const forumCreateTopicMutation = r'''
  mutation ForumCreateTopic($input: CreateForumTopicWithQuotesInput!) {
    createForumTopicWithQuotes(input: $input) {
      id effectiveLocale categoryId authorId title slug status isPinned isLocked replyCount createdAt
    }
  }
''';

/// Create a reply for a topic; the returned id is parsed as an integrity echo
/// while the host navigates with the known topic id (Next only checks null).
const forumCreateReplyMutation = r'''
  mutation ForumCreateReply($topicId: UUID!, $input: CreateForumReplyWithQuotesInput!) {
    createForumReplyWithQuotes(topicId: $topicId, input: $input) {
      id effectiveLocale topicId authorId contentPlainText status parentReplyId createdAt updatedAt
    }
  }
''';

/// Mark a topic read for the signed-in user (`FORUM_TOPICS_READ` required).
/// `tenantId` is omitted so the server derives it from the session, like every
/// other storefront read.
const forumMarkTopicReadMutation = r'''
  mutation ForumMarkTopicRead($topicId: UUID!, $locale: String) {
    markForumStorefrontTopicRead(topicId: $topicId, locale: $locale) {
      topicId
    }
  }
''';

/// Ports the owner's `RichTextDocument::from_plain_text`: one paragraph per
/// blank-line separated block, lines trimmed and joined with a single space,
/// empty blocks dropped. The result stays inside the `discussion` profile the
/// forum boundary enforces.
Map<String, Object?> forumPlainTextDocument(String text) {
  final paragraphs = <Map<String, Object?>>[];
  for (final block in text.split('\n\n')) {
    final lines = <String>[];
    for (final line in block.split('\n')) {
      final trimmed = line.trim();
      if (trimmed.isNotEmpty) lines.add(trimmed);
    }
    if (lines.isEmpty) continue;
    paragraphs.add(<String, Object?>{
      'type': 'paragraph',
      'content': <Map<String, Object?>>[
        <String, Object?>{'type': 'text', 'text': lines.join(' ')},
      ],
    });
  }
  return <String, Object?>{'type': 'doc', 'content': paragraphs};
}

/// Ports the Next `canReplyToTopic`: a reply is offered while the topic is
/// open and not locked; the signed-in gate happens at submit time.
bool forumCanReplyToTopic(String status, bool isLocked) =>
    status.toLowerCase() == 'open' && !isLocked;

/// The host overrides this with its live storefront session state; the
/// package default keeps standalone screens (and tests) anonymous so the
/// gated member-card read is never attempted without a session.
final forumAuthenticatedProvider = Provider<bool>((_) => false);

final forumRepositoryProvider = Provider<ForumRepository>((ref) => throw StateError(
      'forumRepositoryProvider must be overridden by the storefront host',
    ));

/// Owner-side bounds from `api/category-pages.ts`: PaginationInput clamps
/// each page to 100 and the collection never exceeds 2048 categories.
const forumCategoryPageSize = 100;
const forumMaxForumCategories = 2048;

enum ForumTopicOrder {
  latest('LATEST'),
  top('TOP');

  const ForumTopicOrder(this.wire);
  final String wire;
}

class ForumCategory {
  const ForumCategory({
    required this.id,
    required this.effectiveLocale,
    required this.name,
    required this.slug,
    required this.description,
    required this.icon,
    required this.color,
    required this.parentId,
    required this.topicCount,
    required this.replyCount,
  });

  final String id;
  final String effectiveLocale;
  final String name;
  final String slug;
  final String? description;
  final String? icon;
  final String? color;
  final String? parentId;
  final int topicCount;
  final int replyCount;
}

class ForumCategoryPage {
  const ForumCategoryPage({required this.items, required this.total});

  final List<ForumCategory> items;
  final int total;
}

class ForumTopicItem {
  const ForumTopicItem({
    required this.id,
    required this.effectiveLocale,
    required this.categoryId,
    required this.authorId,
    required this.title,
    required this.slug,
    required this.status,
    required this.isPinned,
    required this.isLocked,
    required this.replyCount,
    required this.createdAt,
    required this.solutionReplyId,
    required this.voteScore,
  });

  final String id;
  final String effectiveLocale;
  final String categoryId;
  final String? authorId;
  final String title;
  final String slug;
  final String status;
  final bool isPinned;
  final bool isLocked;
  final int replyCount;
  final String createdAt;
  final String? solutionReplyId;
  final int? voteScore;
}

class ForumTopicPage {
  const ForumTopicPage({required this.items, required this.nextCursor});

  final List<ForumTopicItem> items;
  final String? nextCursor;

  static const empty = ForumTopicPage(items: <ForumTopicItem>[], nextCursor: null);
}

class ForumTopic {
  const ForumTopic({
    required this.id,
    required this.effectiveLocale,
    required this.categoryId,
    required this.authorId,
    required this.title,
    required this.slug,
    required this.bodyPlainText,
    required this.status,
    required this.tags,
    required this.isPinned,
    required this.isLocked,
    required this.replyCount,
    required this.createdAt,
    required this.updatedAt,
  });

  final String id;
  final String effectiveLocale;
  final String categoryId;
  final String? authorId;
  final String title;
  final String slug;
  final String bodyPlainText;
  final String status;
  final List<String> tags;
  final bool isPinned;
  final bool isLocked;
  final int replyCount;
  final String createdAt;
  final String updatedAt;
}

class ForumReply {
  const ForumReply({
    required this.id,
    required this.effectiveLocale,
    required this.topicId,
    required this.authorId,
    required this.contentPlainText,
    required this.status,
    required this.parentReplyId,
    required this.createdAt,
    required this.updatedAt,
  });

  final String id;
  final String effectiveLocale;
  final String topicId;
  final String? authorId;
  final String contentPlainText;
  final String status;
  final String? parentReplyId;
  final String createdAt;
  final String updatedAt;
}

class ForumReplyPage {
  const ForumReplyPage({required this.items, required this.nextCursor});

  final List<ForumReply> items;
  final String? nextCursor;

  static const empty = ForumReplyPage(items: <ForumReply>[], nextCursor: null);
}

class ForumAuthorProfile {
  const ForumAuthorProfile({
    required this.userId,
    required this.handle,
    required this.displayName,
    required this.tags,
    required this.avatarMediaId,
    required this.preferredLocale,
  });

  final String userId;
  final String handle;
  final String displayName;
  final List<String> tags;
  final String? avatarMediaId;
  final String? preferredLocale;
}

class ForumUserStats {
  const ForumUserStats({
    required this.topicCount,
    required this.replyCount,
    required this.solutionCount,
  });

  final int topicCount;
  final int replyCount;
  final int solutionCount;
}

class ForumMemberCard {
  const ForumMemberCard({
    required this.userId,
    required this.profile,
    required this.forumStats,
  });

  final String userId;
  final ForumAuthorProfile profile;
  final ForumUserStats forumStats;
}

/// One root category plus every descendant flattened into navigation pills
/// with a `root / child` display path (ported from Next's
/// `buildCategoryOverviewHierarchy`).
class ForumCategoryGroup {
  const ForumCategoryGroup({
    required this.category,
    required this.pills,
    required this.totalTopicCount,
    required this.totalReplyCount,
  });

  final ForumCategory category;
  final List<ForumCategoryPill> pills;
  final int totalTopicCount;
  final int totalReplyCount;
}

class ForumCategoryPill {
  const ForumCategoryPill({required this.category, required this.displayName});

  final ForumCategory category;
  final String displayName;
}

/// Flatten every descendant under its root so the overview renders a
/// bounded category tree of any owner-supported depth as searchable pills.
/// A malformed orphan/cycle must not silently remove an otherwise visible
/// category — the owner normally rejects cycles, but the widget stays
/// bounded (same guard as the Next widget).
List<ForumCategoryGroup> buildForumCategoryHierarchy(List<ForumCategory> categories) {
  final byId = <String, ForumCategory>{for (final c in categories) c.id: c};
  final children = <String, List<ForumCategory>>{};
  for (final category in categories) {
    final parentId = category.parentId;
    if (parentId == null || !byId.containsKey(parentId)) continue;
    children.putIfAbsent(parentId, () => <ForumCategory>[]).add(category);
  }

  final visited = <String>{};
  ForumCategoryGroup group(ForumCategory root) {
    final pills = <ForumCategoryPill>[];
    visited.add(root.id);
    void collect(ForumCategory parent, String path) {
      for (final child in children[parent.id] ?? const <ForumCategory>[]) {
        if (visited.contains(child.id)) continue;
        visited.add(child.id);
        final displayName = '$path / ${child.name}';
        pills.add(ForumCategoryPill(category: child, displayName: displayName));
        collect(child, displayName);
      }
    }

    collect(root, root.name);
    var topicTotal = root.topicCount;
    var replyTotal = root.replyCount;
    for (final pill in pills) {
      topicTotal += pill.category.topicCount;
      replyTotal += pill.category.replyCount;
    }
    return ForumCategoryGroup(
      category: root,
      pills: pills,
      totalTopicCount: topicTotal,
      totalReplyCount: replyTotal,
    );
  }

  final roots = categories
      .where((c) => c.parentId == null || !byId.containsKey(c.parentId))
      .toList(growable: false);
  final result = <ForumCategoryGroup>[
    for (final root in roots)
      if (!visited.contains(root.id)) group(root),
  ];
  for (final category in categories) {
    if (!visited.contains(category.id)) result.add(group(category));
  }
  return result;
}

/// A root match means the entire visible branch matches; otherwise retain
/// only descendant matches while keeping their root as navigation context.
List<ForumCategoryGroup> filterForumCategoryHierarchy(
  List<ForumCategoryGroup> hierarchy,
  String searchQuery,
) {
  final q = searchQuery.trim().toLowerCase();
  if (q.isEmpty) return hierarchy;

  final result = <ForumCategoryGroup>[];
  for (final item in hierarchy) {
    final root = item.category;
    final matchesRoot = root.name.toLowerCase().contains(q) ||
        root.slug.toLowerCase().contains(q) ||
        (root.description?.toLowerCase().contains(q) ?? false);
    if (matchesRoot) {
      result.add(item);
      continue;
    }
    final pills = item.pills
        .where((pill) =>
            pill.displayName.toLowerCase().contains(q) ||
            pill.category.slug.toLowerCase().contains(q) ||
            (pill.category.description?.toLowerCase().contains(q) ?? false))
        .toList(growable: false);
    if (pills.isNotEmpty) {
      result.add(ForumCategoryGroup(
        category: root,
        pills: pills,
        totalTopicCount: item.totalTopicCount,
        totalReplyCount: item.totalReplyCount,
      ));
    }
  }
  return result;
}

abstract interface class ForumRepository {
  /// Complete bounded, audience-visible category tree (owner pagination
  /// invariants enforced while collecting).
  Future<ForumCategoryPage> fetchAllCategories();

  /// One cursor page of the audience topic feed.
  Future<ForumTopicPage> fetchTopics({
    String? categoryId,
    String? after,
    ForumTopicOrder order = ForumTopicOrder.latest,
    bool solvedOnly = false,
    String? search,
  });

  /// `null` = the topic is not visible to this audience (not an error).
  Future<ForumTopic?> fetchTopic({required String id});

  /// One cursor page of thread replies.
  Future<ForumReplyPage> fetchReplies({required String topicId, String? after});

  /// Batches of at most 100 ids, deduplicated; an empty id list is a
  /// legitimate no-op (no request).
  Future<List<ForumMemberCard>> fetchMemberCards({required List<String> userIds});

  /// Creates a topic in [categoryId] from a plain-text body and returns the
  /// created topic id. The body is admitted against the `from_plain_text`
  /// document shape; an empty title or body throws [FormatException] before
  /// any request.
  Future<String> createForumTopic({
    required String categoryId,
    required String title,
    required String body,
  });

  /// Creates a reply under [topicId] from a plain-text body and returns the
  /// created reply id. An empty body throws [FormatException] before any
  /// request.
  Future<String> createForumReply({
    required String topicId,
    required String content,
  });

  /// Marks [topicId] read for the signed-in user; requires a session.
  Future<void> markTopicRead({required String topicId});
}

class GraphQlForumRepository implements ForumRepository {
  GraphQlForumRepository({required this.client, this.locale});

  final GraphQLClient client;
  final String? locale;

  static final _uuid = RegExp(
    r'^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$',
  );

  Future<Map<String, dynamic>> _query(
    String document,
    Map<String, Object?> variables,
  ) async {
    final result = await client.query(QueryOptions(
      document: gql(document),
      fetchPolicy: FetchPolicy.networkOnly,
      variables: variables,
    ));
    final exception = result.exception;
    if (exception != null) throw exception;
    final data = result.data;
    if (data == null) {
      throw const FormatException('Malformed forum response');
    }
    return data;
  }

  /// Mutations share `_query`'s transport handling but go through
  /// `client.mutate`, mirroring the notifications package.
  Future<Map<String, dynamic>> _mutate(
    String document,
    Map<String, Object?> variables,
  ) async {
    final result = await client.mutate(MutationOptions(
      document: gql(document),
      variables: variables,
    ));
    final exception = result.exception;
    if (exception != null) throw exception;
    final data = result.data;
    if (data == null) {
      throw const FormatException('Malformed forum response');
    }
    return data;
  }

  Object? _root(Map<String, dynamic> data, String root) {
    if (!data.containsKey(root)) {
      throw FormatException('Malformed forum response ($root)');
    }
    return data[root];
  }

  @override
  Future<ForumCategoryPage> fetchAllCategories() async {
    final items = <ForumCategory>[];
    final seen = <String>{};
    int? total;
    for (var offset = 0;
        offset < forumMaxForumCategories;
        offset += forumCategoryPageSize) {
      final data = await _query(forumCategoriesQuery, <String, Object?>{
        'locale': locale,
        'pagination': <String, Object?>{
          'offset': offset,
          'limit': forumCategoryPageSize,
        },
      });
      final connection = _root(data, 'forumStorefrontCategories');
      int pageTotal;
      List<ForumCategory> pageItems;
      if (connection == null) {
        // Next's readForumCategoryConnection(null) yields an empty page.
        pageTotal = 0;
        pageItems = const <ForumCategory>[];
      } else {
        if (connection is! Map<String, dynamic>) {
          throw const FormatException('Malformed forum response (categories)');
        }
        final pageInfo = connection['pageInfo'];
        if (pageInfo is! Map<String, dynamic>) {
          throw const FormatException('Malformed forum response (categories)');
        }
        pageTotal = _readInt(pageInfo['totalCount'], 'categories.totalCount');
        final rawItems = connection['items'];
        if (rawItems is! List<Object?>) {
          throw const FormatException('Malformed forum response (categories)');
        }
        pageItems = <ForumCategory>[
          for (final item in rawItems)
            _readCategory(_expectMap(item, 'categories.items')),
        ];
      }
      if (pageTotal < 0 ||
          pageTotal > forumMaxForumCategories ||
          (total != null && pageTotal != total)) {
        throw const FormatException(
          'Forum category total changed during pagination',
        );
      }
      total = pageTotal;
      final expectedLength = pageTotal - offset;
      final expected = expectedLength < 0
          ? 0
          : (expectedLength < forumCategoryPageSize
              ? expectedLength
              : forumCategoryPageSize);
      if (pageItems.length != expected) {
        throw const FormatException('Forum category page is incomplete');
      }
      for (final item in pageItems) {
        if (!seen.add(item.id)) {
          throw const FormatException(
            'Forum category page contains a duplicate',
          );
        }
        items.add(item);
      }
      if (items.length == total) {
        return ForumCategoryPage(items: items, total: total);
      }
    }
    throw const FormatException(
      'Forum category pagination exceeded the owner limit',
    );
  }

  @override
  Future<ForumTopicPage> fetchTopics({
    String? categoryId,
    String? after,
    ForumTopicOrder order = ForumTopicOrder.latest,
    bool solvedOnly = false,
    String? search,
  }) async {
    final trimmedSearch = search?.trim();
    final variables = <String, Object?>{
      'locale': locale,
      'order': order.wire,
      'solvedOnly': solvedOnly,
    };
    if (categoryId != null) variables['categoryId'] = categoryId;
    if (after != null) variables['after'] = after;
    if (trimmedSearch != null && trimmedSearch.isNotEmpty) {
      variables['search'] = trimmedSearch;
    }
    final data = await _query(forumTopicsQuery, variables);
    final connection = _root(data, 'forumStorefrontAudienceTopics');
    if (connection == null) return ForumTopicPage.empty;
    if (connection is! Map<String, dynamic>) {
      throw const FormatException('Malformed forum response (topics)');
    }
    final rawItems = connection['items'];
    if (rawItems is! List<Object?>) {
      throw const FormatException('Malformed forum response (topics)');
    }
    return ForumTopicPage(
      items: <ForumTopicItem>[
        for (final item in rawItems)
          _readTopicItem(_expectMap(item, 'topics.items')),
      ],
      nextCursor: _optionalString(connection['nextCursor'], 'topics.nextCursor'),
    );
  }

  @override
  Future<ForumTopic?> fetchTopic({required String id}) async {
    // The owner route resolves a UUID compatibility path; anything else is
    // a terminal not-found, never a read against a malformed identifier.
    if (!_uuid.hasMatch(id)) return null;
    final data = await _query(forumTopicQuery, <String, Object?>{
      'id': id,
      'locale': locale,
    });
    final node = _root(data, 'forumStorefrontAudienceTopic');
    if (node == null) return null;
    return _readTopic(_expectMap(node, 'topic'));
  }

  @override
  Future<ForumReplyPage> fetchReplies({
    required String topicId,
    String? after,
  }) async {
    final variables = <String, Object?>{
      'topicId': topicId,
      'locale': locale,
    };
    if (after != null) variables['after'] = after;
    final data = await _query(forumRepliesQuery, variables);
    final connection = _root(data, 'forumStorefrontReplies');
    if (connection == null) return ForumReplyPage.empty;
    if (connection is! Map<String, dynamic>) {
      throw const FormatException('Malformed forum response (replies)');
    }
    final rawItems = connection['items'];
    if (rawItems is! List<Object?>) {
      throw const FormatException('Malformed forum response (replies)');
    }
    return ForumReplyPage(
      items: <ForumReply>[
        for (final item in rawItems)
          _readReply(_expectMap(item, 'replies.items')),
      ],
      nextCursor: _optionalString(connection['nextCursor'], 'replies.nextCursor'),
    );
  }

  @override
  Future<List<ForumMemberCard>> fetchMemberCards({
    required List<String> userIds,
  }) async {
    final ids = userIds.toSet().toList(growable: false);
    final cards = <ForumMemberCard>[];
    for (var offset = 0; offset < ids.length; offset += 100) {
      final end = offset + 100 < ids.length ? offset + 100 : ids.length;
      final data = await _query(forumMemberCardsQuery, <String, Object?>{
        'userIds': ids.sublist(offset, end),
        'locale': locale,
      });
      final rawCards = _root(data, 'forumMemberCards');
      if (rawCards == null) continue;
      if (rawCards is! List<Object?>) {
        throw const FormatException('Malformed forum response (member cards)');
      }
      for (final card in rawCards) {
        cards.add(_readMemberCard(_expectMap(card, 'memberCards')));
      }
    }
    return cards;
  }

  /// The locale is required for writes because the owner's input carries it as
  /// a non-null field (Next's composer always has one from the section).
  String _writeLocale() {
    final requestLocale = locale;
    if (requestLocale == null) {
      throw const FormatException('A forum locale is required for posting');
    }
    return requestLocale;
  }

  @override
  Future<String> createForumTopic({
    required String categoryId,
    required String title,
    required String body,
  }) async {
    final document = forumPlainTextDocument(body);
    if ((document['content'] as List<Object?>).isEmpty) {
      throw const FormatException('A forum topic body must contain text');
    }
    final trimmedTitle = title.trim();
    if (trimmedTitle.isEmpty) {
      throw const FormatException('A forum topic title is required');
    }
    final requestLocale = _writeLocale();
    final data = await _mutate(forumCreateTopicMutation, <String, Object?>{
      'input': <String, Object?>{
        'locale': requestLocale,
        'categoryId': categoryId,
        'title': trimmedTitle,
        'body': document,
        // The storefront composer has no tag or quote surface yet; Next sends
        // the same empty lists.
        'tags': <String>[],
        'quotes': <Object?>[],
      },
    });
    final node = _root(data, 'createForumTopicWithQuotes');
    if (node is! Map<String, dynamic>) {
      throw const FormatException('Malformed forum response (create topic)');
    }
    return _readString(node['id'], 'createdTopic.id');
  }

  @override
  Future<String> createForumReply({
    required String topicId,
    required String content,
  }) async {
    final document = forumPlainTextDocument(content);
    if ((document['content'] as List<Object?>).isEmpty) {
      throw const FormatException('A forum reply must contain text');
    }
    final requestLocale = _writeLocale();
    final data = await _mutate(forumCreateReplyMutation, <String, Object?>{
      'topicId': topicId,
      'input': <String, Object?>{
        'locale': requestLocale,
        'content': document,
        // v1 replies attach to the topic itself; Next passes the parent id
        // only when replying to a specific message.
        'parentReplyId': null,
        'quotes': <Object?>[],
      },
    });
    final node = _root(data, 'createForumReplyWithQuotes');
    if (node is! Map<String, dynamic>) {
      throw const FormatException('Malformed forum response (create reply)');
    }
    return _readString(node['id'], 'createdReply.id');
  }

  @override
  Future<void> markTopicRead({required String topicId}) async {
    final data = await _mutate(forumMarkTopicReadMutation, <String, Object?>{
      'topicId': topicId,
      'locale': locale,
    });
    final node = _root(data, 'markForumStorefrontTopicRead');
    if (node is! Map<String, dynamic>) {
      throw const FormatException('Malformed forum response (mark read)');
    }
    final echo = _readString(node['topicId'], 'markRead.topicId');
    if (echo.toLowerCase() != topicId.toLowerCase()) {
      throw const FormatException(
        'Forum mark-read response does not match the topic',
      );
    }
  }
}

Map<String, dynamic> _expectMap(Object? value, String name) {
  if (value is! Map<String, dynamic>) {
    throw FormatException('$name is malformed');
  }
  return value;
}

String _readString(Object? value, String name) {
  if (value is! String) throw FormatException('$name is missing');
  return value;
}

String? _optionalString(Object? value, String name) {
  if (value == null) return null;
  if (value is! String) throw FormatException('$name is malformed');
  return value;
}

int _readInt(Object? value, String name) {
  if (value is! int) throw FormatException('$name is missing');
  return value;
}

int? _optionalInt(Object? value, String name) {
  if (value == null) return null;
  if (value is! int) throw FormatException('$name is malformed');
  return value;
}

bool _readBool(Object? value, String name) {
  if (value is! bool) throw FormatException('$name is missing');
  return value;
}

List<String> _readStringList(Object? value, String name) {
  if (value is! List<Object?>) throw FormatException('$name is malformed');
  final result = <String>[];
  for (final item in value) {
    if (item is! String) throw FormatException('$name is malformed');
    result.add(item);
  }
  return result;
}

ForumCategory _readCategory(Map<String, dynamic> raw) => ForumCategory(
      id: _readString(raw['id'], 'category.id'),
      effectiveLocale: _readString(raw['effectiveLocale'], 'category.effectiveLocale'),
      name: _readString(raw['name'], 'category.name'),
      slug: _readString(raw['slug'], 'category.slug'),
      description: _optionalString(raw['description'], 'category.description'),
      icon: _optionalString(raw['icon'], 'category.icon'),
      color: _optionalString(raw['color'], 'category.color'),
      parentId: _optionalString(raw['parentId'], 'category.parentId'),
      topicCount: _readInt(raw['topicCount'], 'category.topicCount'),
      replyCount: _readInt(raw['replyCount'], 'category.replyCount'),
    );

ForumTopicItem _readTopicItem(Map<String, dynamic> raw) => ForumTopicItem(
      id: _readString(raw['id'], 'topic.id'),
      effectiveLocale: _readString(raw['effectiveLocale'], 'topic.effectiveLocale'),
      categoryId: _readString(raw['categoryId'], 'topic.categoryId'),
      authorId: _optionalString(raw['authorId'], 'topic.authorId'),
      title: _readString(raw['title'], 'topic.title'),
      slug: _readString(raw['slug'], 'topic.slug'),
      status: _readString(raw['status'], 'topic.status'),
      isPinned: _readBool(raw['isPinned'], 'topic.isPinned'),
      isLocked: _readBool(raw['isLocked'], 'topic.isLocked'),
      replyCount: _readInt(raw['replyCount'], 'topic.replyCount'),
      createdAt: _readString(raw['createdAt'], 'topic.createdAt'),
      solutionReplyId: _optionalString(raw['solutionReplyId'], 'topic.solutionReplyId'),
      voteScore: _optionalInt(raw['voteScore'], 'topic.voteScore'),
    );

ForumTopic _readTopic(Map<String, dynamic> raw) => ForumTopic(
      id: _readString(raw['id'], 'topic.id'),
      effectiveLocale: _readString(raw['effectiveLocale'], 'topic.effectiveLocale'),
      categoryId: _readString(raw['categoryId'], 'topic.categoryId'),
      authorId: _optionalString(raw['authorId'], 'topic.authorId'),
      title: _readString(raw['title'], 'topic.title'),
      slug: _readString(raw['slug'], 'topic.slug'),
      bodyPlainText: _readString(raw['bodyPlainText'], 'topic.bodyPlainText'),
      status: _readString(raw['status'], 'topic.status'),
      tags: _readStringList(raw['tags'], 'topic.tags'),
      isPinned: _readBool(raw['isPinned'], 'topic.isPinned'),
      isLocked: _readBool(raw['isLocked'], 'topic.isLocked'),
      replyCount: _readInt(raw['replyCount'], 'topic.replyCount'),
      createdAt: _readString(raw['createdAt'], 'topic.createdAt'),
      updatedAt: _readString(raw['updatedAt'], 'topic.updatedAt'),
    );

ForumReply _readReply(Map<String, dynamic> raw) => ForumReply(
      id: _readString(raw['id'], 'reply.id'),
      effectiveLocale: _readString(raw['effectiveLocale'], 'reply.effectiveLocale'),
      topicId: _readString(raw['topicId'], 'reply.topicId'),
      authorId: _optionalString(raw['authorId'], 'reply.authorId'),
      contentPlainText: _readString(raw['contentPlainText'], 'reply.contentPlainText'),
      status: _readString(raw['status'], 'reply.status'),
      parentReplyId: _optionalString(raw['parentReplyId'], 'reply.parentReplyId'),
      createdAt: _readString(raw['createdAt'], 'reply.createdAt'),
      updatedAt: _readString(raw['updatedAt'], 'reply.updatedAt'),
    );

ForumMemberCard _readMemberCard(Map<String, dynamic> raw) {
  final profile = _expectMap(raw['profile'], 'memberCard.profile');
  final stats = _expectMap(raw['forumStats'], 'memberCard.forumStats');
  return ForumMemberCard(
    userId: _readString(raw['userId'], 'memberCard.userId'),
    profile: ForumAuthorProfile(
      userId: _readString(profile['userId'], 'profile.userId'),
      handle: _readString(profile['handle'], 'profile.handle'),
      displayName: _readString(profile['displayName'], 'profile.displayName'),
      tags: _readStringList(profile['tags'], 'profile.tags'),
      avatarMediaId: _optionalString(profile['avatarMediaId'], 'profile.avatarMediaId'),
      preferredLocale: _optionalString(profile['preferredLocale'], 'profile.preferredLocale'),
    ),
    forumStats: ForumUserStats(
      topicCount: _readInt(stats['topicCount'], 'forumStats.topicCount'),
      replyCount: _readInt(stats['replyCount'], 'forumStats.replyCount'),
      solutionCount: _readInt(stats['solutionCount'], 'forumStats.solutionCount'),
    ),
  );
}
