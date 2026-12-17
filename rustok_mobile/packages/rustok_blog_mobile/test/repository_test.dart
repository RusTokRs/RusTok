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

  group('comment write path (ported from the Next comment composer)', () {
    test('blogPlainTextDocument follows the from_plain_text port', () {
      expect(
        blogPlainTextDocument('First line\nsecond line\n\nSecond block'),
        <String, Object?>{
          'type': 'doc',
          'content': <Map<String, Object?>>[
            <String, Object?>{
              'type': 'paragraph',
              'content': <Map<String, Object?>>[
                <String, Object?>{'type': 'text', 'text': 'First line second line'},
              ],
            },
            <String, Object?>{
              'type': 'paragraph',
              'content': <Map<String, Object?>>[
                <String, Object?>{'type': 'text', 'text': 'Second block'},
              ],
            },
          ],
        },
      );
      expect((blogPlainTextDocument('  \n \n')['content'] as List), isEmpty);
    });

    test('blogNewCommandId is a version-4 UUID', () {
      final id = blogNewCommandId();
      expect(
        id,
        matches(RegExp(
          r'^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$',
        )),
      );
      expect(blogNewCommandId(), isNot(id));
    });

    test('the submission journal reuses ids until acknowledged', () {
      final journal = BlogCommentSubmissionJournal();
      final allocated = <String>[];
      String allocate() {
        final id = 'command-${allocated.length}';
        allocated.add(id);
        return id;
      }

      final first = journal.commandIdFor('post:root', 'fingerprint-a', allocate);
      final repeated = journal.commandIdFor('post:root', 'fingerprint-a', allocate);
      expect(first, repeated);
      expect(allocated, hasLength(1));
      // A different payload or scope allocates a fresh identity.
      expect(
        journal.commandIdFor('post:root', 'fingerprint-b', allocate),
        isNot(first),
      );
      expect(
        journal.commandIdFor('post:comment-1', 'fingerprint-a', allocate),
        isNot(first),
      );

      journal.acknowledge(first!);
      expect(
        journal.commandIdFor('post:root', 'fingerprint-a', allocate),
        isNot(first),
      );
      expect(allocated, hasLength(4));
    });

    test('a full journal fails the submission after 32 entries', () {
      final journal = BlogCommentSubmissionJournal();
      var counter = 0;
      for (var i = 0; i < 32; i++) {
        expect(
          journal.commandIdFor('scope', 'fingerprint-$i', () => 'id-${counter++}'),
          isNotNull,
        );
      }
      expect(journal.commandIdFor('scope', 'overflow', () => 'id-overflow'), isNull);
    });

    test('createBlogComment admits before any request and posts owner input',
        () async {
      final requests = <Request>[];
      final repo = repository(requests, Response(
        data: const {'createBlogComment': {'id': 'comment-new'}},
        response: const {},
      ));

      await expectLater(
        repo.createBlogComment(postId: 'post', content: '  \n ', commandId: 'cmd'),
        throwsFormatException,
      );
      expect(requests, isEmpty);

      final id = await repo.createBlogComment(
        postId: 'post-1',
        content: 'Hello\nworld\n\nMore',
        commandId: '0f8fad5b-d9cb-469f-a165-70867728950e',
        parentCommentId: 'comment-9',
      );
      expect(id, 'comment-new');
      expect(requests, hasLength(1));
      expect(requests.single.variables, <String, dynamic>{
        'tenantId': 'tenant',
        'postId': 'post-1',
        'input': <String, dynamic>{
          'commandId': '0f8fad5b-d9cb-469f-a165-70867728950e',
          'locale': 'ru',
          'content': blogPlainTextDocument('Hello\nworld\n\nMore'),
          'parentCommentId': 'comment-9',
        },
      });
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
