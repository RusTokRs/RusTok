import 'dart:convert';
import 'dart:math';

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:graphql/client.dart';

class BlogPostSummary {
  const BlogPostSummary({required this.id, required this.title, this.slug,
    this.excerpt, this.categoryName, this.tags = const [], this.publishedAt});

  factory BlogPostSummary.fromJson(Map<String, dynamic> json) => BlogPostSummary(
    id: _required(json['id'], 'Blog post ID'), title: _required(json['title'], 'Blog post title', allowEmpty: true),
    slug: _optional(json['slug']), excerpt: _optional(json['excerpt']),
    categoryName: _optional(json['categoryName']),
    tags: (json['tags'] as List?)?.whereType<String>().toList() ?? const [],
    publishedAt: _optional(json['publishedAt']),
  );

  final String id;
  final String title;
  final String? slug;
  final String? excerpt;
  final String? categoryName;
  final List<String> tags;
  final String? publishedAt;
}

class BlogPostPage {
  const BlogPostPage({required this.items, this.nextCursor});
  final List<BlogPostSummary> items;
  final String? nextCursor;
}

class BlogComment {
  const BlogComment({required this.id, required this.content, this.authorId});
  factory BlogComment.fromJson(Map<String, dynamic> json) => BlogComment(
    id: _required(json['id'], 'Blog comment ID'), content: _required(json['contentPreview'], 'Blog comment content', allowEmpty: true),
    authorId: _optional(json['authorId']),
  );
  final String id;
  final String content;
  final String? authorId;
}

class BlogPostDetail {
  const BlogPostDetail({required this.post, required this.content,
    required this.comments, required this.commentTotal, required this.commentsAvailability,
    this.commentsCachedSnapshot = false});
  final BlogPostSummary post;
  final String content;
  final List<BlogComment> comments;
  final int commentTotal;
  final String commentsAvailability;
  final bool commentsCachedSnapshot;
}

abstract interface class BlogRepository {
  Future<BlogPostPage> list({String? after, String? tag, String? categoryId});
  Future<BlogPostDetail?> post(String slug, {int commentsPage = 1});

  /// Creates a top-level or threaded comment and returns its id. The body is
  /// admitted against the `from_plain_text` document shape; an empty body
  /// throws [FormatException] before any request. [commandId] is the
  /// caller's submission identity (see [BlogCommentSubmissionJournal]).
  Future<String> createBlogComment({
    required String postId,
    required String content,
    required String commandId,
    String? parentCommentId,
  });
}

final blogRepositoryProvider = Provider<BlogRepository>((ref) => throw StateError(
  'The host must provide the Blog repository and tenant context.',
));

/// The host overrides this with its live storefront session state; the
/// package default keeps standalone screens (and tests) anonymous so the
/// composer renders its sign-in notice instead of the form.
final blogAuthenticatedProvider = Provider<bool>((_) => false);

const blogPostsQuery = r'''
query MobileBlogPosts($tenantId: UUID!, $filter: PublicPostsFilter) {
  publicBlogPosts(tenantId: $tenantId, filter: $filter) {
    items { id title slug excerpt categoryName tags publishedAt }
    nextCursor
  }
}''';

const blogPostQuery = r'''
query MobileBlogPost($tenantId: UUID!, $slug: String!, $locale: String, $commentsPage: Int, $commentsPerPage: Int) {
  postBySlug(tenantId: $tenantId, slug: $slug, locale: $locale) {
    id title slug excerpt categoryName tags publishedAt effectiveLocale
    contentPlainText
    publicComments(locale: $locale, page: $commentsPage, perPage: $commentsPerPage) {
      availability cachedSnapshot total items { id contentPreview authorId }
    }
  }
}''';

/// Write path: create a comment and return its id. The selection mirrors the
/// Next `CREATE_BLOG_COMMENT_MUTATION` minus the rich `content { document
/// html }` payload the mobile surface never transports.
const blogCreateCommentMutation = r'''
mutation CreateBlogComment($tenantId: UUID!, $postId: UUID!, $input: CreateBlogCommentInput!) {
  createBlogComment(tenantId: $tenantId, postId: $postId, input: $input) {
    id requestedLocale effectiveLocale postId authorId contentPlainText status parentCommentId createdAt updatedAt
  }
}''';

/// Ports the owner's `RichTextDocument::from_plain_text`: one paragraph per
/// blank-line separated block, lines trimmed and joined with a single space,
/// empty blocks dropped. The result stays inside the `comment` profile the
/// blog boundary enforces.
Map<String, Object?> blogPlainTextDocument(String text) {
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

/// RFC 4122 version-4 UUID built from `Random.secure()` — the Dart stand-in
/// for the Next composer's `crypto.randomUUID()` command id.
String blogNewCommandId() {
  final random = Random.secure();
  final bytes = List<int>.generate(16, (_) => random.nextInt(256));
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  final hex = bytes.map((byte) => byte.toRadixString(16).padLeft(2, '0')).join();
  return '${hex.substring(0, 8)}-${hex.substring(8, 12)}-${hex.substring(12, 16)}'
      '-${hex.substring(16, 20)}-${hex.substring(20)}';
}

/// Ports the Next `CommentSubmissionJournal`: the same (scope, payload)
/// reuses its command id until acknowledged, so a repeated tap with the same
/// content never creates a second comment; the journal holds at most 32
/// entries and a full journal fails the submission.
class BlogCommentSubmissionJournal {
  final Map<String, String> _entries = <String, String>{};

  String? commandIdFor(
    String scope,
    String payloadFingerprint,
    String Function() allocate,
  ) {
    final key = jsonEncode(<Object?>[scope, payloadFingerprint]);
    final existing = _entries[key];
    if (existing != null) return existing;
    if (_entries.length >= 32) return null;
    final commandId = allocate();
    _entries[key] = commandId;
    return commandId;
  }

  void acknowledge(String commandId) {
    _entries.removeWhere((_, id) => id == commandId);
  }
}

class GraphQlBlogRepository implements BlogRepository {
  GraphQlBlogRepository({required this.client, String? tenantId,
    this.resolveTenantId, required this.locale}) : tenantId = tenantId;

  final GraphQLClient client;
  final String? tenantId;
  final Future<String> Function()? resolveTenantId;
  final String locale;

  Future<String> _tenantId() async {
    final id = tenantId ?? await resolveTenantId?.call();
    if (id == null || id.trim().isEmpty) throw StateError('A storefront tenant ID is required.');
    return id;
  }

  @override
  Future<BlogPostPage> list({String? after, String? tag, String? categoryId}) async {
    final data = await _query(blogPostsQuery, {
      'tenantId': await _tenantId(),
      'filter': <String, dynamic>{'perPage': 9, 'locale': locale,
        if (after != null) 'after': after, if (tag != null) 'tag': tag,
        if (categoryId != null) 'categoryId': categoryId},
    });
    final payload = _object(data['publicBlogPosts'], 'publicBlogPosts');
    if (!payload.containsKey('nextCursor')) throw const FormatException('Blog pagination response is incomplete');
    final cursor = payload['nextCursor'];
    if (cursor != null && (cursor is! String || cursor.isEmpty || cursor.trim() != cursor)) {
      throw const FormatException('Blog pagination cursor is invalid');
    }
    return BlogPostPage(
      items: _items(payload['items']).map(BlogPostSummary.fromJson).toList(),
      nextCursor: cursor as String?,
    );
  }

  @override
  Future<BlogPostDetail?> post(String slug, {int commentsPage = 1}) async {
    final data = await _query(blogPostQuery, {'tenantId': await _tenantId(), 'slug': slug,
      'locale': locale, 'commentsPage': commentsPage, 'commentsPerPage': 20});
    if (!data.containsKey('postBySlug')) throw const FormatException('Blog post response is incomplete');
    if (data['postBySlug'] == null) return null;
    final payload = _object(data['postBySlug'], 'postBySlug');
    final comments = _object(payload['publicComments'], 'publicComments');
    final total = comments['total'];
    if (total is! int || total < 0) throw const FormatException('Blog comment total is invalid');
    final availability = _required(comments['availability'], 'Blog comments availability');
    if (!const {'AVAILABLE', 'DISABLED', 'READ_ONLY', 'UNAVAILABLE', 'TIMEOUT'}.contains(availability)) {
      throw const FormatException('Blog comments availability is invalid');
    }
    final cached = comments['cachedSnapshot'];
    if (cached != null && cached is! bool) throw const FormatException('Blog comments snapshot is invalid');
    if (payload['contentPlainText'] is! String) throw const FormatException('Blog post content is incomplete');
    return BlogPostDetail(
      post: BlogPostSummary.fromJson(payload), content: payload['contentPlainText'] as String,
      comments: _items(comments['items']).map(BlogComment.fromJson).toList(),
      commentTotal: total, commentsAvailability: availability, commentsCachedSnapshot: cached == true,
    );
  }

  Future<Map<String, dynamic>> _query(String document, Map<String, dynamic> variables) async {
    final result = await client.query(QueryOptions(document: gql(document),
      variables: variables, fetchPolicy: FetchPolicy.networkOnly));
    if (result.hasException) throw result.exception!;
    return _object(result.data, 'GraphQL response');
  }

  /// Mutations share `_query`'s transport handling but go through
  /// `client.mutate`, mirroring the notifications and forum packages.
  Future<Map<String, dynamic>> _mutate(String document, Map<String, dynamic> variables) async {
    final result = await client.mutate(MutationOptions(document: gql(document),
      variables: variables));
    if (result.hasException) throw result.exception!;
    return _object(result.data, 'GraphQL response');
  }

  @override
  Future<String> createBlogComment({
    required String postId,
    required String content,
    required String commandId,
    String? parentCommentId,
  }) async {
    final document = blogPlainTextDocument(content);
    if ((document['content'] as List<Object?>).isEmpty) {
      throw const FormatException('A blog comment must contain text');
    }
    final data = await _mutate(blogCreateCommentMutation, <String, dynamic>{
      'tenantId': await _tenantId(),
      'postId': postId,
      'input': <String, dynamic>{
        'commandId': commandId,
        'locale': locale,
        'content': document,
        'parentCommentId': parentCommentId,
      },
    });
    final payload = _object(data['createBlogComment'], 'createBlogComment');
    return _required(payload['id'], 'Blog comment ID');
  }
}

String _required(Object? value, String name, {bool allowEmpty = false}) {
  if (value is String && (allowEmpty || value.trim().isNotEmpty)) return value;
  throw FormatException('$name response is invalid');
}
String? _optional(Object? value) => value is String && value.trim().isNotEmpty ? value.trim() : null;
Map<String, dynamic> _object(Object? value, String name) {
  if (value is Map<String, dynamic>) return value;
  throw FormatException('$name response is invalid');
}
List<Map<String, dynamic>> _items(Object? value) {
  if (value is List && value.every((item) => item is Map<String, dynamic>)) {
    return value.cast<Map<String, dynamic>>();
  }
  throw const FormatException('Blog collection response is invalid');
}
