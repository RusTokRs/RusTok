// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'package:flutter_test/flutter_test.dart';
import 'package:graphql/client.dart';
import 'package:rustok_forum_mobile/rustok_forum_mobile.dart';

void main() {
  GraphQlForumRepository repository(
    List<Request> requests,
    Response Function(Request request) respond,
  ) {
    return GraphQlForumRepository(
      client: GraphQLClient(
        cache: GraphQLCache(),
        link: Link.function((request, [forward]) {
          requests.add(request);
          return Stream.value(respond(request));
        }),
      ),
      locale: 'en',
    );
  }

  Response data(Map<String, dynamic> value) =>
      Response(data: value, response: const {});
  Response errors(List<GraphQLError> list) =>
      Response(errors: list, response: const {});

  Map<String, dynamic> categoryItem({
    required String id,
    required String name,
    String slug = '',
    String? parentId,
    String? description,
    int topicCount = 1,
    int replyCount = 2,
  }) =>
      <String, dynamic>{
        'id': id,
        'effectiveLocale': 'en',
        'name': name,
        'slug': slug.isEmpty ? name.toLowerCase() : slug,
        'description': description,
        'icon': null,
        'color': '#3b82f6',
        'parentId': parentId,
        'topicCount': topicCount,
        'replyCount': replyCount,
      };

  Map<String, dynamic> categoryConnection(
    List<dynamic> items,
    int total,
  ) =>
      <String, dynamic>{
        'forumStorefrontCategories': <String, dynamic>{
          'pageInfo': <String, dynamic>{'totalCount': total},
          'items': items,
        },
      };

  Map<String, dynamic> topicItem({
    String id = 'topic-1',
    String title = 'Hello world',
    String slug = 'hello-world',
    String status = 'open',
    bool isPinned = false,
    bool isLocked = false,
    int replyCount = 3,
    String? solutionReplyId,
    int? voteScore = 7,
    String authorId = 'user-1',
  }) =>
      <String, dynamic>{
        'id': id,
        'effectiveLocale': 'en',
        'categoryId': 'cat-1',
        'authorId': authorId,
        'title': title,
        'slug': slug,
        'status': status,
        'isPinned': isPinned,
        'isLocked': isLocked,
        'replyCount': replyCount,
        'createdAt': '2026-01-15T10:00:00Z',
        'solutionReplyId': solutionReplyId,
        'voteScore': voteScore,
      };

  Map<String, dynamic> topicDetail({
    String id = '11111111-1111-4111-8111-111111111111',
    String authorId = 'user-1',
  }) =>
      <String, dynamic>{
        'id': id,
        'effectiveLocale': 'en',
        'categoryId': 'cat-1',
        'authorId': authorId,
        'title': 'Thread one',
        'slug': 'thread-one',
        'bodyPlainText': 'Opening post body',
        'status': 'open',
        'tags': <String>['intro'],
        'isPinned': false,
        'isLocked': false,
        'replyCount': 1,
        'createdAt': '2026-01-15T10:00:00Z',
        'updatedAt': '2026-01-16T10:00:00Z',
      };

  Map<String, dynamic> replyItem({
    String id = 'reply-1',
    String authorId = 'user-2',
  }) =>
      <String, dynamic>{
        'id': id,
        'effectiveLocale': 'en',
        'topicId': '11111111-1111-4111-8111-111111111111',
        'authorId': authorId,
        'contentPlainText': 'First reply',
        'status': 'open',
        'parentReplyId': null,
        'createdAt': '2026-01-16T11:00:00Z',
        'updatedAt': '2026-01-16T11:00:00Z',
      };

  Map<String, dynamic> memberCard(String userId, {String handle = 'ada'}) =>
      <String, dynamic>{
        'userId': userId,
        'profile': <String, dynamic>{
          'userId': userId,
          'handle': handle,
          'displayName': 'Ada Lovelace',
          'tags': <String>[],
          'avatarMediaId': null,
          'preferredLocale': 'en',
        },
        'forumStats': <String, dynamic>{
          'topicCount': 3,
          'replyCount': 2,
          'solutionCount': 1,
        },
      };

  ForumCategory category({
    required String id,
    required String name,
    String? parentId,
    String? description,
    int topicCount = 1,
    int replyCount = 1,
  }) =>
      ForumCategory(
        id: id,
        effectiveLocale: 'en',
        name: name,
        slug: name.toLowerCase(),
        description: description,
        icon: null,
        color: null,
        parentId: parentId,
        topicCount: topicCount,
        replyCount: replyCount,
      );

  test('fetchAllCategories collects bounded pages with owner invariants',
      () async {
    final requests = <Request>[];
    final allItems = <dynamic>[
      for (var i = 0; i < 150; i++)
        categoryItem(id: 'cat-$i', name: 'Category $i'),
    ];
    final repo = repository(requests, (request) {
      final pagination =
          request.variables['pagination'] as Map<String, dynamic>;
      final offset = pagination['offset'] as int;
      final limit = pagination['limit'] as int;
      expect(limit, forumCategoryPageSize);
      return data(categoryConnection(
        allItems.skip(offset).take(limit).toList(growable: false),
        allItems.length,
      ));
    });

    final page = await repo.fetchAllCategories();

    expect(page.total, 150);
    expect(page.items, hasLength(150));
    expect(page.items.first.id, 'cat-0');
    expect(page.items.last.id, 'cat-149');
    expect(requests, hasLength(2));
    expect(requests.first.variables['locale'], 'en');
    expect(requests.first.variables['pagination'],
        <String, dynamic>{'offset': 0, 'limit': forumCategoryPageSize});
    expect(requests.last.variables['pagination'],
        <String, dynamic>{'offset': forumCategoryPageSize, 'limit': forumCategoryPageSize});
  });

  test('fetchAllCategories rejects a drifting total', () async {
    final requests = <Request>[];
    var page = 0;
    final repo = repository(requests, (request) {
      page += 1;
      final items = page == 1
          ? <dynamic>[
              for (var i = 0; i < 100; i++)
                categoryItem(id: 'cat-$i', name: 'C$i'),
            ]
          : <dynamic>[categoryItem(id: 'cat-100', name: 'C100')];
      return data(categoryConnection(items, page == 1 ? 150 : 140));
    });

    await expectLater(
      repo.fetchAllCategories(),
      throwsA(predicate((error) =>
          error is FormatException &&
          error.message == 'Forum category total changed during pagination')),
    );
  });

  test('fetchAllCategories rejects an incomplete page', () async {
    final requests = <Request>[];
    final repo = repository(requests, (request) {
      return data(categoryConnection(
        <dynamic>[categoryItem(id: 'cat-0', name: 'Only one')],
        200,
      ));
    });

    await expectLater(
      repo.fetchAllCategories(),
      throwsA(predicate((error) =>
          error is FormatException &&
          error.message == 'Forum category page is incomplete')),
    );
  });

  test('fetchAllCategories rejects duplicate ids across pages', () async {
    final requests = <Request>[];
    var page = 0;
    final repo = repository(requests, (request) {
      page += 1;
      final items = page == 1
          ? <dynamic>[
              for (var i = 0; i < 100; i++)
                categoryItem(id: 'cat-$i', name: 'C$i'),
            ]
          : <dynamic>[
              categoryItem(id: 'cat-0', name: 'Duplicate'),
              for (var i = 101; i < 150; i++)
                categoryItem(id: 'cat-$i', name: 'C$i'),
            ];
      return data(categoryConnection(items, 150));
    });

    await expectLater(
      repo.fetchAllCategories(),
      throwsA(predicate((error) =>
          error is FormatException &&
          error.message == 'Forum category page contains a duplicate')),
    );
  });

  test('fetchAllCategories treats a null connection as an empty forum',
      () async {
    final requests = <Request>[];
    final repo = repository(requests,
        (request) => data(<String, dynamic>{'forumStorefrontCategories': null}));

    final page = await repo.fetchAllCategories();

    expect(page.items, isEmpty);
    expect(page.total, 0);
    expect(requests, hasLength(1));
  });

  test('fetchTopics transports the canonical owner selection', () async {
    final requests = <Request>[];
    final repo = repository(requests, (request) => data(
          <String, dynamic>{
            'forumStorefrontAudienceTopics': <String, dynamic>{
              'nextCursor': 'cursor-1',
              'items': <dynamic>[
                topicItem(solutionReplyId: 'reply-9', voteScore: 5),
                topicItem(
                  id: 'topic-2',
                  title: 'Locked thread',
                  status: 'closed',
                  isPinned: true,
                  isLocked: true,
                  voteScore: null,
                ),
              ],
            },
          },
        ));

    final page = await repo.fetchTopics(
      categoryId: 'cat-1',
      after: 'cursor-0',
      order: ForumTopicOrder.top,
      solvedOnly: true,
      search: '  needle  ',
    );

    expect(page.nextCursor, 'cursor-1');
    expect(page.items, hasLength(2));
    expect(page.items.first.solutionReplyId, 'reply-9');
    expect(page.items.first.voteScore, 5);
    expect(page.items.last.isPinned, isTrue);
    expect(page.items.last.isLocked, isTrue);
    expect(page.items.last.voteScore, isNull);
    final variables = requests.single.variables;
    expect(variables['categoryId'], 'cat-1');
    expect(variables['after'], 'cursor-0');
    expect(variables['order'], 'TOP');
    expect(variables['solvedOnly'], isTrue);
    expect(variables['search'], 'needle');
    expect(variables.containsKey('perPage'), isFalse);
    expect(variables.containsKey('tenantId'), isFalse);
    expect(variables.containsKey('tenantSlug'), isFalse);
  });

  test('fetchTopics maps a null connection onto an empty page', () async {
    final requests = <Request>[];
    final repo = repository(
        requests,
        (request) => data(
            <String, dynamic>{'forumStorefrontAudienceTopics': null}));

    final page = await repo.fetchTopics();

    expect(page.items, isEmpty);
    expect(page.nextCursor, isNull);
    expect(requests.single.variables.containsKey('categoryId'), isFalse);
    expect(requests.single.variables['order'], 'LATEST');
    expect(requests.single.variables['solvedOnly'], isFalse);
    expect(requests.single.variables.containsKey('search'), isFalse);
  });

  test('fetchTopic reads the detail and treats null as not visible', () async {
    final requests = <Request>[];
    final repo = repository(requests, (request) => data(
          <String, dynamic>{
            'forumStorefrontAudienceTopic': topicDetail(),
          },
        ));

    final topic = await repo.fetchTopic(
        id: '11111111-1111-4111-8111-111111111111');

    expect(topic, isNotNull);
    expect(topic!.title, 'Thread one');
    expect(topic.bodyPlainText, 'Opening post body');
    expect(topic.tags, <String>['intro']);
    expect(requests.single.variables['id'],
        '11111111-1111-4111-8111-111111111111');
    expect(requests.single.variables.containsKey('tenantId'), isFalse);

    final missing = repository(
      <Request>[],
      (request) => data(<String, dynamic>{'forumStorefrontAudienceTopic': null}),
    );
    expect(await missing.fetchTopic(id: '11111111-1111-4111-8111-111111111111'),
        isNull);
  });

  test('fetchTopic never reads a malformed identifier', () async {
    final requests = <Request>[];
    final repo = repository(requests, (request) => data(
          <String, dynamic>{'forumStorefrontAudienceTopic': topicDetail()},
        ));

    expect(await repo.fetchTopic(id: '../etc/passwd'), isNull);
    expect(await repo.fetchTopic(id: 'not-a-uuid'), isNull);
    expect(requests, isEmpty);
  });

  test('fetchTopic rejects a response without the requested root', () async {
    final requests = <Request>[];
    final repo =
        repository(requests, (request) => data(<String, dynamic>{'other': 1}));

    await expectLater(
      repo.fetchTopic(id: '11111111-1111-4111-8111-111111111111'),
      throwsA(predicate((error) =>
          error is FormatException &&
          error.message ==
              'Malformed forum response (forumStorefrontAudienceTopic)')),
    );
  });

  test('fetchReplies pages thread replies with cursor', () async {
    final requests = <Request>[];
    final repo = repository(requests, (request) => data(
          <String, dynamic>{
            'forumStorefrontReplies': <String, dynamic>{
              'nextCursor': null,
              'items': <dynamic>[replyItem()],
            },
          },
        ));

    final page = await repo.fetchReplies(
      topicId: '11111111-1111-4111-8111-111111111111',
      after: 'cursor-0',
    );

    expect(page.items, hasLength(1));
    expect(page.items.single.contentPlainText, 'First reply');
    expect(page.nextCursor, isNull);
    expect(requests.single.variables['after'], 'cursor-0');
    expect(requests.single.variables.containsKey('tenantId'), isFalse);
  });

  test('fetchMemberCards dedupes ids and chunks batches of 100', () async {
    final requests = <Request>[];
    final repo = repository(requests, (request) {
      final ids = (request.variables['userIds'] as List<dynamic>).cast<String>();
      return data(<String, dynamic>{
        'forumMemberCards': <dynamic>[
          for (final id in ids) memberCard(id),
        ],
      });
    });

    final deduped = await repo.fetchMemberCards(
        userIds: <String>['u1', 'u1', 'u2']);
    expect(deduped, hasLength(2));
    expect(requests, hasLength(1));
    expect(requests.single.variables['userIds'], <String>['u1', 'u2']);

    final many = await repo.fetchMemberCards(
        userIds: <String>[for (var i = 0; i < 250; i++) 'user-$i']);
    expect(many, hasLength(250));
    expect(requests, hasLength(4));
    expect((requests[1].variables['userIds'] as List).length, 100);
    expect((requests[3].variables['userIds'] as List).length, 50);

    final none = <Request>[];
    final emptyRepo = repository(none, (request) => data(
          <String, dynamic>{'forumMemberCards': <dynamic>[]},
        ));
    expect(await emptyRepo.fetchMemberCards(userIds: const <String>[]), isEmpty);
    expect(none, isEmpty);
  });

  test('a denied owner read surfaces as a failed request', () async {
    final requests = <Request>[];
    final repo = repository(
        requests,
        (request) => errors(<GraphQLError>[
          GraphQLError(message: 'Permission denied: forum_topics:read required'),
        ]));

    await expectLater(
      repo.fetchAllCategories(),
      throwsA(isA<OperationException>()),
    );
  });

  group('write path (ported from the Next composer and owner boundary)', () {
    test('forumPlainTextDocument follows the from_plain_text port', () {
      expect(
        forumPlainTextDocument('First line\nsecond line\n\nSecond block'),
        <String, Object?>{
          'type': 'doc',
          'content': <Map<String, Object?>>[
            <String, Object?>{
              'type': 'paragraph',
              'content': <Map<String, Object?>>[
                <String, Object?>{
                  'type': 'text',
                  'text': 'First line second line',
                },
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
      // Whitespace-only input collapses to an empty document.
      expect((forumPlainTextDocument('  \n \n')['content'] as List), isEmpty);
      // Empty blocks between separators are dropped.
      expect(
        (forumPlainTextDocument('\n\n\nafter\n\n\n')['content'] as List),
        hasLength(1),
      );
    });

    test('createForumTopic admits before any request and posts owner input',
        () async {
      final requests = <Request>[];
      final repo = repository(requests, (request) {
        return data(<String, dynamic>{
          'createForumTopicWithQuotes': <String, dynamic>{'id': 'topic-new'},
        });
      });

      // Empty body fails before I/O (the web composer's first gate).
      await expectLater(
        repo.createForumTopic(categoryId: 'cat-1', title: 'T', body: ' \n\n '),
        throwsA(isA<FormatException>()),
      );
      // Empty title fails before I/O (the web composer's second gate).
      await expectLater(
        repo.createForumTopic(categoryId: 'cat-1', title: '   ', body: 'Body'),
        throwsA(isA<FormatException>()),
      );
      expect(requests, isEmpty);

      final id = await repo.createForumTopic(
        categoryId: 'cat-1',
        title: '  Pinned rules  ',
        body: 'Hello\nworld\n\nMore',
      );
      expect(id, 'topic-new');
      expect(requests, hasLength(1));
      final input = requests.single.variables['input'] as Map<String, dynamic>;
      expect(input['locale'], 'en');
      expect(input['categoryId'], 'cat-1');
      expect(input['title'], 'Pinned rules');
      expect(input['tags'], isEmpty);
      expect(input['quotes'], isEmpty);
      // The owner input carries no slug/metadata/channelSlugs from mobile.
      expect(input.containsKey('slug'), isFalse);
      expect(input.containsKey('metadata'), isFalse);
      expect(input['body'], forumPlainTextDocument('Hello\nworld\n\nMore'));
    });

    test('createForumReply posts a discussion document under the topic',
        () async {
      final requests = <Request>[];
      final repo = repository(requests, (request) {
        return data(<String, dynamic>{
          'createForumReplyWithQuotes': <String, dynamic>{'id': 'reply-new'},
        });
      });

      await expectLater(
        repo.createForumReply(topicId: 'topic-1', content: '   \n  '),
        throwsA(isA<FormatException>()),
      );
      expect(requests, isEmpty);

      final id = await repo.createForumReply(
        topicId: '11111111-1111-4111-8111-111111111111',
        content: 'Thanks!\n\nSee you',
      );
      expect(id, 'reply-new');
      expect(requests.single.variables['topicId'],
          '11111111-1111-4111-8111-111111111111');
      expect(requests.single.variables.containsKey('tenantId'), isFalse);
      final input = requests.single.variables['input'] as Map<String, dynamic>;
      expect(input['parentReplyId'], isNull);
      expect(input['quotes'], isEmpty);
      expect(input['content'], forumPlainTextDocument('Thanks!\n\nSee you'));
    });

    test('writes require a locale before any request', () async {
      final requests = <Request>[];
      final repo = GraphQlForumRepository(
        client: GraphQLClient(
          cache: GraphQLCache(),
          link: Link.function((request, [forward]) {
            requests.add(request);
            return Stream.value(data(<String, dynamic>{
              'createForumTopicWithQuotes': <String, dynamic>{'id': 'x'},
            }));
          }),
        ),
        locale: null,
      );
      await expectLater(
        repo.createForumTopic(categoryId: 'c', title: 'T', body: 'B'),
        throwsA(isA<FormatException>()),
      );
      expect(requests, isEmpty);
    });

    test('markTopicRead sends the topic and validates the echo', () async {
      final requests = <Request>[];
      final repo = repository(requests, (request) {
        return data(<String, dynamic>{
          'markForumStorefrontTopicRead': <String, dynamic>{
            'topicId': '11111111-1111-4111-8111-111111111111',
          },
        });
      });

      await repo.markTopicRead(topicId: '11111111-1111-4111-8111-111111111111');
      expect(requests, hasLength(1));
      expect(requests.single.variables['topicId'],
          '11111111-1111-4111-8111-111111111111');
      expect(requests.single.variables['locale'], 'en');
      expect(requests.single.variables.containsKey('tenantId'), isFalse);

      final mismatch = <Request>[];
      final badRepo = repository(mismatch, (request) {
        return data(<String, dynamic>{
          'markForumStorefrontTopicRead': <String, dynamic>{'topicId': 'other'},
        });
      });
      await expectLater(
        badRepo.markTopicRead(topicId: '11111111-1111-4111-8111-111111111111'),
        throwsA(isA<FormatException>()),
      );
    });

    test('a denied write surfaces as a failed request', () async {
      final requests = <Request>[];
      final repo = repository(requests, (request) {
        return errors(<GraphQLError>[
          GraphQLError(message: 'Unauthenticated'),
        ]);
      });

      await expectLater(
        repo.createForumReply(topicId: 'topic-1', content: 'Body text'),
        throwsA(isA<OperationException>()),
      );
    });
  });

  group('category hierarchy (ported from the Next widget)', () {
    test('flattens descendants under roots with display paths', () {
      final hierarchy = buildForumCategoryHierarchy(<ForumCategory>[
        category(
          id: 'root',
          name: 'General',
          topicCount: 4,
          replyCount: 6,
        ),
        category(id: 'child', name: 'Intros', parentId: 'root',
            topicCount: 1, replyCount: 2),
        category(id: 'grand', name: 'Rules', parentId: 'child',
            topicCount: 3, replyCount: 4),
      ]);

      expect(hierarchy, hasLength(1));
      final group = hierarchy.single;
      expect(group.category.id, 'root');
      expect(group.pills.map((pill) => pill.displayName),
          <String>['General / Intros', 'General / Intros / Rules']);
      expect(group.totalTopicCount, 4 + 1 + 3);
      expect(group.totalReplyCount, 6 + 2 + 4);
    });

    test('a cycle never removes an otherwise visible category', () {
      final hierarchy = buildForumCategoryHierarchy(<ForumCategory>[
        category(id: 'a', name: 'A', parentId: 'b'),
        category(id: 'b', name: 'B', parentId: 'a'),
      ]);

      expect(hierarchy.map((group) => group.category.id).toSet(),
          <String>{'a', 'b'});
    });

    test('filtering keeps a matching root branch intact', () {
      final hierarchy = buildForumCategoryHierarchy(<ForumCategory>[
        category(id: 'root', name: 'General', description: 'Talk about anything'),
        category(id: 'child', name: 'Intros', parentId: 'root'),
      ]);

      final matched = filterForumCategoryHierarchy(hierarchy, 'anything');
      expect(matched.single.pills, hasLength(1));

      final descendantOnly = filterForumCategoryHierarchy(hierarchy, 'intros');
      expect(descendantOnly.single.category.id, 'root');
      expect(descendantOnly.single.pills.single.category.id, 'child');

      expect(filterForumCategoryHierarchy(hierarchy, 'missing'), isEmpty);
    });
  });
}
