import 'package:flutter_test/flutter_test.dart';
import 'package:graphql/client.dart';
import 'package:rustok_blog_mobile/rustok_blog_mobile.dart';

void main() {
  GraphQlBlogRepository repository(List<Request> requests, Response response) => GraphQlBlogRepository(
    client: GraphQLClient(cache: GraphQLCache(), link: Link.function((request, [forward]) {
      requests.add(request);
      return Stream.value(response);
    })), tenantId: 'tenant', locale: 'ru',
  );
  const post = <String, dynamic>{'id': 'id', 'title': 'Article', 'slug': ' article ', 'excerpt': null,
    'categoryName': null, 'tags': <String>[], 'publishedAt': null, 'contentPlainText': 'Body',
    'publicComments': {'availability': 'AVAILABLE', 'cachedSnapshot': false, 'total': 1,
      'items': [{'id': 'comment', 'contentPreview': 'Hello', 'authorId': null}]}};

  test('list preserves opaque cursors and detail maps comments availability', () async {
    final requests = <Request>[];
    final list = repository(requests, Response(data: const {'publicBlogPosts': {'items': [], 'nextCursor': 'opaque'}}, response: const {}));
    expect((await list.list(after: 'previous', tag: 'news')).nextCursor, 'opaque');
    expect(requests.single.variables, {'tenantId': 'tenant', 'filter': {'perPage': 9, 'locale': 'ru',
      'after': 'previous', 'tag': 'news'}});
    final detail = repository(requests, Response(data: const {'postBySlug': post}, response: const {}));
    final value = await detail.post('article', commentsPage: 2);
    expect(value?.post.slug, 'article');
    expect(value?.content, 'Body');
    expect(value?.comments.single.content, 'Hello');
    expect(value?.commentsAvailability, 'AVAILABLE');
    expect(value?.commentsCachedSnapshot, isFalse);
    expect(requests.last.variables, {'tenantId': 'tenant', 'slug': 'article', 'locale': 'ru',
      'commentsPage': 2, 'commentsPerPage': 20});
  });

  test('missing cursor, malformed cursor and unknown comments availability are not empty states', () async {
    for (final payload in [<String, dynamic>{'items': []}, <String, dynamic>{'items': [], 'nextCursor': ' '},
      <String, dynamic>{'items': [], 'nextCursor': 7}]) {
      final list = repository(<Request>[], Response(data: {'publicBlogPosts': payload}, response: const {}));
      await expectLater(list.list(), throwsFormatException);
    }
    final unknown = Map<String, dynamic>.from(post)..['publicComments'] = {'availability': 'UNKNOWN',
      'cachedSnapshot': false, 'total': 0, 'items': []};
    final detail = repository(<Request>[], Response(data: {'postBySlug': unknown}, response: const {}));
    await expectLater(detail.post('article'), throwsFormatException);
  });

  test('explicit null is not found while missing post data is incomplete', () async {
    final missing = repository(<Request>[], Response(data: const {'postBySlug': null}, response: const {}));
    expect(await missing.post('missing'), isNull);
    final incomplete = repository(<Request>[], Response(data: const {}, response: const {}));
    await expectLater(incomplete.post('missing'), throwsFormatException);
  });

  group('comment write path (Comments-owned composer identity)', () {
    test('an empty body is rejected before any request', () async {
      final requests = <Request>[];
      final repo = repository(requests, Response(data: const {'createBlogComment': {'id': 'x'}}, response: const {}));
      await expectLater(
        repo.createBlogComment(postId: 'post', content: '  \n \n', commandId: 'cmd'),
        throwsFormatException,
      );
      expect(requests, isEmpty);
    });

    test('a denied comment write surfaces as a failed request', () async {
      final requests = <Request>[];
      final repo = repository(requests, Response(
        errors: const [GraphQLError(message: 'Permission denied: comments:create required')],
        response: const {},
      ));
      await expectLater(
        repo.createBlogComment(postId: 'post', content: 'Body', commandId: 'cmd'),
        throwsA(isA<OperationException>()),
      );
    });
  });
}
