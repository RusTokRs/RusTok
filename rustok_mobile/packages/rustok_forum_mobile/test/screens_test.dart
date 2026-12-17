// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_forum_mobile/rustok_forum_mobile.dart';

class _FakeForumRepository implements ForumRepository {
  ForumCategoryPage? categories;
  Object? categoriesError;
  ForumTopicPage? topics;
  Object? topicsError;
  ForumTopic? topic;
  Object? topicError;
  ForumReplyPage? replies;
  final List<ForumReplyPage> replyPages = <ForumReplyPage>[];
  Object? repliesError;
  List<ForumMemberCard> cards = const <ForumMemberCard>[];
  Object? cardsError;

  final List<String> calls = <String>[];
  final List<Map<String, Object?>> topicCalls = <Map<String, Object?>>[];
  final List<String?> replyAfter = <String?>[];

  @override
  Future<ForumCategoryPage> fetchAllCategories() async {
    calls.add('categories');
    final error = categoriesError;
    if (error != null) throw error;
    return categories ??
        const ForumCategoryPage(items: <ForumCategory>[], total: 0);
  }

  @override
  Future<ForumTopicPage> fetchTopics({
    String? categoryId,
    String? after,
    ForumTopicOrder order = ForumTopicOrder.latest,
    bool solvedOnly = false,
    String? search,
  }) async {
    calls.add('topics');
    topicCalls.add(<String, Object?>{
      'categoryId': categoryId,
      'after': after,
      'order': order.wire,
      'solvedOnly': solvedOnly,
      'search': search,
    });
    final error = topicsError;
    if (error != null) throw error;
    return topics ?? ForumTopicPage.empty;
  }

  @override
  Future<ForumTopic?> fetchTopic({required String id}) async {
    calls.add('topic');
    final error = topicError;
    if (error != null) throw error;
    return topic;
  }

  @override
  Future<ForumReplyPage> fetchReplies({
    required String topicId,
    String? after,
  }) async {
    calls.add('replies');
    replyAfter.add(after);
    final error = repliesError;
    if (error != null) throw error;
    if (replyPages.isNotEmpty) return replyPages.removeAt(0);
    return replies ?? ForumReplyPage.empty;
  }

  @override
  Future<List<ForumMemberCard>> fetchMemberCards({
    required List<String> userIds,
  }) async {
    calls.add('cards');
    final error = cardsError;
    if (error != null) throw error;
    return cards;
  }

  final List<Map<String, Object?>> createTopicCalls =
      <Map<String, Object?>>[];
  final List<Map<String, Object?>> createReplyCalls =
      <Map<String, Object?>>[];
  final List<String> markReadCalls = <String>[];
  String createdTopicId = 'topic-new';
  String createdReplyId = 'reply-new';
  Object? createTopicError;
  Object? createReplyError;
  Object? markReadError;

  @override
  Future<String> createForumTopic({
    required String categoryId,
    required String title,
    required String body,
  }) async {
    createTopicCalls.add(<String, Object?>{
      'categoryId': categoryId,
      'title': title,
      'body': body,
    });
    final error = createTopicError;
    if (error != null) throw error;
    return createdTopicId;
  }

  @override
  Future<String> createForumReply({
    required String topicId,
    required String content,
  }) async {
    createReplyCalls.add(<String, Object?>{
      'topicId': topicId,
      'content': content,
    });
    final error = createReplyError;
    if (error != null) throw error;
    return createdReplyId;
  }

  @override
  Future<void> markTopicRead({required String topicId}) async {
    markReadCalls.add(topicId);
    final error = markReadError;
    if (error != null) throw error;
  }
}

ForumCategory _category({
  required String id,
  required String name,
  String? parentId,
  String? description,
  int topicCount = 1,
  int replyCount = 2,
}) =>
    ForumCategory(
      id: id,
      effectiveLocale: 'en',
      name: name,
      slug: name.toLowerCase().replaceAll(' ', '-'),
      description: description,
      icon: null,
      color: '#3b82f6',
      parentId: parentId,
      topicCount: topicCount,
      replyCount: replyCount,
    );

ForumTopicItem _topicItem({
  required String id,
  required String title,
  String status = 'open',
  bool isPinned = false,
  bool isLocked = false,
  String? solutionReplyId,
  int? voteScore,
  int replyCount = 3,
  String authorId = 'user-1',
}) =>
    ForumTopicItem(
      id: id,
      effectiveLocale: 'en',
      categoryId: 'cat-1',
      authorId: authorId,
      title: title,
      slug: 'slug-$id',
      status: status,
      isPinned: isPinned,
      isLocked: isLocked,
      replyCount: replyCount,
      createdAt: '2026-01-15T10:00:00Z',
      solutionReplyId: solutionReplyId,
      voteScore: voteScore,
    );

ForumTopic _topic({
  String authorId = 'user-1',
  String status = 'open',
  bool isLocked = false,
}) =>
    ForumTopic(
      id: '11111111-1111-4111-8111-111111111111',
      effectiveLocale: 'en',
      categoryId: 'cat-1',
      authorId: authorId,
      title: 'Thread one',
      slug: 'thread-one',
      bodyPlainText: 'Opening post body',
      status: status,
      tags: const <String>['intro'],
      isPinned: false,
      isLocked: isLocked,
      replyCount: 1,
      createdAt: '2026-01-15T10:00:00Z',
      updatedAt: '2026-01-16T10:00:00Z',
    );

ForumReply _reply({
  required String id,
  required String content,
  String authorId = 'user-2',
}) =>
    ForumReply(
      id: id,
      effectiveLocale: 'en',
      topicId: '11111111-1111-4111-8111-111111111111',
      authorId: authorId,
      contentPlainText: content,
      status: 'open',
      parentReplyId: null,
      createdAt: '2026-01-16T11:00:00Z',
      updatedAt: '2026-01-16T11:00:00Z',
    );

ForumMemberCard _card(String userId, String handle, String displayName) =>
    ForumMemberCard(
      userId: userId,
      profile: ForumAuthorProfile(
        userId: userId,
        handle: handle,
        displayName: displayName,
        tags: const <String>[],
        avatarMediaId: null,
        preferredLocale: 'en',
      ),
      forumStats: const ForumUserStats(
        topicCount: 3,
        replyCount: 2,
        solutionCount: 1,
      ),
    );

Widget _app(
  ForumRepository repository, {
  bool authenticated = false,
  required Widget child,
}) =>
    ProviderScope(
      overrides: <Override>[
        forumRepositoryProvider.overrideWithValue(repository),
        forumAuthenticatedProvider.overrideWithValue(authenticated),
      ],
      child: MaterialApp(home: child),
    );

void _noop() {}

void main() {
  testWidgets('category overview renders the bounded tree with owner totals',
      (tester) async {
    final repository = _FakeForumRepository()
      ..categories = ForumCategoryPage(
        items: <ForumCategory>[
          _category(
            id: 'root-1',
            name: 'General',
            description: 'Talk about anything',
            topicCount: 4,
            replyCount: 6,
          ),
          _category(
            id: 'child-1',
            name: 'Intros',
            parentId: 'root-1',
            topicCount: 1,
            replyCount: 2,
          ),
        ],
        total: 2,
      );
    var opened = '';
    await tester.pumpWidget(_app(
      repository,
      child: ForumScreen(
        onBack: _noop,
        onOpenCategory: (id) => opened = id,
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.byKey(const Key('forum-categories')), findsOneWidget);
    expect(find.text('Forum'), findsOneWidget);
    expect(find.text('1 Root Categories'), findsOneWidget);
    expect(find.text('1 Subcategories'), findsOneWidget);
    expect(find.text('5 Total Topics'), findsOneWidget);
    expect(find.text('General'), findsOneWidget);
    expect(find.text('/general'), findsOneWidget);
    expect(find.text('Talk about anything'), findsOneWidget);
    expect(find.text('5 topics'), findsOneWidget);
    expect(find.text('8 replies'), findsOneWidget);
    expect(find.text('lang: en'), findsOneWidget);
    expect(find.byKey(const Key('forum-pill-child-1')), findsOneWidget);

    await tester.tap(find.byKey(const Key('forum-category-card-root-1')));
    expect(opened, 'root-1');
  });

  testWidgets('a failed category read offers an honest retry',
      (tester) async {
    final repository = _FakeForumRepository()
      ..categoriesError = StateError('owner read failed');
    await tester.pumpWidget(_app(
      repository,
      child: ForumScreen(onBack: _noop, onOpenCategory: (_) {}),
    ));
    await tester.pumpAndSettle();

    expect(find.byKey(const Key('forum-load-error')), findsOneWidget);
    expect(find.text('The forum could not be loaded right now.'), findsOneWidget);
    expect(find.text('Try again'), findsOneWidget);
    expect(find.byKey(const Key('forum-empty-categories')), findsNothing);

    repository.categoriesError = null;
    repository.categories = ForumCategoryPage(
      items: <ForumCategory>[
        _category(id: 'root-1', name: 'General'),
      ],
      total: 1,
    );
    await tester.tap(find.byKey(const Key('forum-retry')));
    await tester.pumpAndSettle();

    expect(find.byKey(const Key('forum-category-card-root-1')), findsOneWidget);
    expect(repository.calls, <String>['categories', 'categories']);
  });

  testWidgets('topic feed renders badges, counts and the owner selection',
      (tester) async {
    final repository = _FakeForumRepository()
      ..topics = ForumTopicPage(
        items: <ForumTopicItem>[
          _topicItem(
            id: 'topic-1',
            title: 'Hello world',
            isPinned: true,
            solutionReplyId: 'reply-9',
            voteScore: 5,
          ),
          _topicItem(
            id: 'topic-2',
            title: 'Locked thread',
            status: 'closed',
            isLocked: true,
            voteScore: null,
          ),
        ],
        nextCursor: 'cursor-1',
      );
    var opened = '';
    await tester.pumpWidget(_app(
      repository,
      child: ForumCategoryScreen(
        categoryId: 'cat-1',
        onBack: _noop,
        onOpenTopic: (id) => opened = id,
        onCreateTopic: () {},
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.byKey(const Key('forum-topics')), findsOneWidget);
    expect(find.text('Discussions'), findsOneWidget);
    expect(find.text('Topic feed'), findsOneWidget);
    expect(find.text('Latest discussions'), findsOneWidget);
    expect(find.text('2 loaded discussions'), findsOneWidget);
    expect(find.text('Hello world'), findsOneWidget);
    expect(find.text('t/slug-topic-1'), findsOneWidget);
    expect(find.text('Pinned'), findsOneWidget);
    // One tab label plus the solved badge on the first topic.
    expect(find.text('Solved'), findsNWidgets(2));
    expect(find.text('▲ 5'), findsOneWidget);
    expect(find.text('Locked'), findsOneWidget);
    expect(find.text('Closed'), findsOneWidget);
    expect(find.text('Replies'), findsNWidgets(2));
    expect(find.text('3'), findsNWidgets(2));
    expect(find.byKey(const Key('forum-load-more-topics')), findsOneWidget);
    // Anonymous sessions never request member cards (Next's token guard).
    expect(repository.calls.contains('cards'), isFalse);

    final call = repository.topicCalls.single;
    expect(call['categoryId'], 'cat-1');
    expect(call['order'], 'LATEST');
    expect(call['solvedOnly'], isFalse);
    expect(call['search'], isNull);
    expect(call['after'], isNull);

    await tester.tap(find.byKey(const Key('forum-topic-card-topic-1')));
    expect(opened, 'topic-1');
  });

  testWidgets('tabs and search transport the canonical owner filters',
      (tester) async {
    final repository = _FakeForumRepository()
      ..topics = const ForumTopicPage(items: <ForumTopicItem>[], nextCursor: null);
    await tester.pumpWidget(_app(
      repository,
      child: ForumCategoryScreen(
        categoryId: 'cat-1',
        onBack: _noop,
        onOpenTopic: (_) {},
        onCreateTopic: () {},
      ),
    ));
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const Key('forum-tab-top')));
    await tester.pumpAndSettle();
    expect(repository.topicCalls.last['order'], 'TOP');
    expect(repository.topicCalls.last['solvedOnly'], isFalse);

    await tester.tap(find.byKey(const Key('forum-tab-solved')));
    await tester.pumpAndSettle();
    expect(repository.topicCalls.last['solvedOnly'], isTrue);

    await tester.enterText(find.byKey(const Key('forum-search')), 'needle');
    await tester.pumpAndSettle();
    expect(repository.topicCalls.last['search'], 'needle');
    expect(repository.topicCalls.last['order'], 'LATEST');
  });

  testWidgets('an empty filtered feed offers clear filters',
      (tester) async {
    final repository = _FakeForumRepository()
      ..topics = const ForumTopicPage(items: <ForumTopicItem>[], nextCursor: null);
    await tester.pumpWidget(_app(
      repository,
      child: ForumCategoryScreen(
        categoryId: 'cat-1',
        onBack: _noop,
        onOpenTopic: (_) {},
        onCreateTopic: () {},
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.byKey(const Key('forum-empty-topics')), findsOneWidget);
    expect(find.text('No topics yet'), findsOneWidget);
    expect(find.text('Be the first to start a conversation in this section!'),
        findsOneWidget);

    await tester.enterText(find.byKey(const Key('forum-search')), 'zzz');
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('forum-no-matching')), findsOneWidget);
    expect(find.text('No matching discussions found'), findsOneWidget);
    expect(find.text('Clear filters'), findsOneWidget);

    await tester.tap(find.byKey(const Key('forum-clear-filters')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('forum-empty-topics')), findsOneWidget);
    expect(find.text('Clear filters'), findsNothing);
  });

  testWidgets('thread view renders the opening post and replies',
      (tester) async {
    final repository = _FakeForumRepository()
      ..topic = _topic()
      ..replies = ForumReplyPage(
        items: <ForumReply>[
          _reply(id: 'rep-1', content: 'First reply'),
        ],
        nextCursor: null,
      );
    await tester.pumpWidget(_app(
      repository,
      child: ForumTopicScreen(
        topicId: '11111111-1111-4111-8111-111111111111',
        onBack: _noop,
        onReply: (_) {},
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.byKey(const Key('forum-topic')), findsOneWidget);
    expect(find.byKey(const Key('forum-title')), findsOneWidget);
    expect(find.text('Thread one'), findsOneWidget);
    expect(find.byKey(const Key('forum-topic-body')), findsOneWidget);
    expect(find.text('Opening post body'), findsOneWidget);
    expect(find.text('#1 OP'), findsOneWidget);
    expect(find.text('Replies'), findsOneWidget);
    expect(find.text('(1)'), findsOneWidget);
    expect(find.text('First reply'), findsOneWidget);
    expect(find.text('Posted on 1/15/2026'), findsOneWidget);
    expect(find.text('Posted on 1/16/2026'), findsOneWidget);
    expect(find.byKey(const Key('forum-replies-empty')), findsNothing);
  });

  testWidgets('an invisible topic resolves to the not-found state',
      (tester) async {
    final repository = _FakeForumRepository()..topic = null;
    var backed = false;
    await tester.pumpWidget(_app(
      repository,
      child: ForumTopicScreen(
        topicId: '11111111-1111-4111-8111-111111111111',
        onBack: () => backed = true,
        onReply: (_) {},
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.byKey(const Key('forum-not-found')), findsOneWidget);
    expect(find.text('Topic not found'), findsOneWidget);
    expect(find.text(
        'This discussion thread does not exist or may have been deleted.'),
        findsOneWidget);

    await tester.tap(find.byKey(const Key('forum-back-to-discussions')));
    expect(backed, isTrue);
  });

  testWidgets('reply cursor pages append without refetching the topic',
      (tester) async {
    final repository = _FakeForumRepository()
      ..topic = _topic()
      ..replyPages.addAll(<ForumReplyPage>[
        ForumReplyPage(
          items: <ForumReply>[_reply(id: 'rep-1', content: 'First reply')],
          nextCursor: 'cursor-1',
        ),
        ForumReplyPage(
          items: <ForumReply>[_reply(id: 'rep-2', content: 'Second reply')],
          nextCursor: null,
        ),
      ]);
    await tester.pumpWidget(_app(
      repository,
      child: ForumTopicScreen(
        topicId: '11111111-1111-4111-8111-111111111111',
        onBack: _noop,
        onReply: (_) {},
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.text('First reply'), findsOneWidget);
    expect(find.byKey(const Key('forum-load-more-replies')), findsOneWidget);

    await tester.tap(find.byKey(const Key('forum-load-more-replies')));
    await tester.pumpAndSettle();

    expect(find.text('Second reply'), findsOneWidget);
    expect(find.byKey(const Key('forum-reply-rep-2')), findsOneWidget);
    expect(repository.replyAfter, <String?>[null, 'cursor-1']);
    expect(repository.calls.where((call) => call == 'topic'), hasLength(1));
    expect(find.byKey(const Key('forum-load-more-replies')), findsNothing);
  });

  testWidgets('member cards stay gated by the storefront session',
      (tester) async {
    final repository = _FakeForumRepository()
      ..topic = _topic()
      ..replies = ForumReplyPage(
        items: <ForumReply>[_reply(id: 'rep-1', content: 'First reply')],
        nextCursor: null,
      )
      ..cards = <ForumMemberCard>[
        _card('user-1', 'ada', 'Ada Lovelace'),
        _card('user-2', 'grace', 'Grace Hopper'),
      ];

    await tester.pumpWidget(_app(
      repository,
      child: ForumTopicScreen(
        topicId: '11111111-1111-4111-8111-111111111111',
        onBack: _noop,
        onReply: (_) {},
      ),
    ));
    await tester.pumpAndSettle();
    expect(repository.calls.contains('cards'), isFalse);
    expect(find.byKey(const Key('forum-author-badge-user-1')), findsNothing);

    await tester.pumpWidget(_app(
      repository,
      authenticated: true,
      child: ForumTopicScreen(
        topicId: '11111111-1111-4111-8111-111111111111',
        onBack: _noop,
        onReply: (_) {},
      ),
    ));
    await tester.pumpAndSettle();
    expect(repository.calls.contains('cards'), isTrue);
    expect(find.byKey(const Key('forum-author-badge-user-1')), findsOneWidget);
    expect(find.text('Ada Lovelace'), findsOneWidget);
    expect(find.text('@ada'), findsOneWidget);
    expect(find.text('3 topics'), findsWidgets);
    expect(find.text('2 replies'), findsWidgets);
    expect(find.text('1 solutions'), findsWidgets);
  });

  testWidgets('a member-card failure stays soft on the thread',
      (tester) async {
    final repository = _FakeForumRepository()
      ..topic = _topic()
      ..replies = const ForumReplyPage(items: <ForumReply>[], nextCursor: null)
      ..cardsError = StateError('profiles unavailable');

    await tester.pumpWidget(_app(
      repository,
      authenticated: true,
      child: ForumTopicScreen(
        topicId: '11111111-1111-4111-8111-111111111111',
        onBack: _noop,
        onReply: (_) {},
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.text('Thread one'), findsOneWidget);
    expect(find.byKey(const Key('forum-cards-error')), findsOneWidget);
    expect(find.text(
        'Member profiles could not be loaded. Discussions are still available.'),
        findsOneWidget);
    expect(find.byKey(const Key('forum-replies-empty')), findsOneWidget);
  });

  testWidgets('the new topic composer gates like the Next submit flow',
      (tester) async {
    final repository = _FakeForumRepository();
    String? signIn;
    String? created;
    await tester.pumpWidget(_app(
      repository,
      authenticated: false,
      child: ForumNewTopicScreen(
        categoryId: 'cat-1',
        onBack: _noop,
        onSignIn: () => signIn = 'pressed',
        onCreated: (id) => created = id,
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.byKey(const Key('forum-new-topic')), findsOneWidget);
    expect(find.byKey(const Key('forum-new-topic-title')), findsOneWidget);

    // Empty body fails first (web order).
    await tester.tap(find.byKey(const Key('forum-submit')));
    await tester.pump();
    expect(find.text('Please enter your message before posting.'),
        findsOneWidget);

    // Missing title fails next.
    await tester.enterText(
        find.byKey(const Key('forum-new-topic-body')), 'Hello body');
    await tester.tap(find.byKey(const Key('forum-submit')));
    await tester.pump();
    expect(find.text('Please provide a topic title.'), findsOneWidget);

    // Then the session gate offers the host sign-in.
    await tester.enterText(
        find.byKey(const Key('forum-new-topic-title')), '  My thread  ');
    await tester.tap(find.byKey(const Key('forum-submit')));
    await tester.pump();
    expect(find.text('Sign in to publish in the forum.'), findsOneWidget);
    await tester.tap(find.byKey(const Key('forum-sign-in')));
    await tester.pump();
    expect(signIn, 'pressed');
    expect(repository.createTopicCalls, isEmpty);
    expect(created, isNull);
  });

  testWidgets('a signed-in submit posts the title and body verbatim',
      (tester) async {
    final repository = _FakeForumRepository();
    String? created;
    await tester.pumpWidget(_app(
      repository,
      authenticated: true,
      child: ForumNewTopicScreen(
        categoryId: 'cat-1',
        onBack: _noop,
        onSignIn: _noop,
        onCreated: (id) => created = id,
      ),
    ));
    await tester.pumpAndSettle();

    await tester.enterText(find.byKey(const Key('forum-new-topic-title')),
        '  Pinned rules  ');
    await tester.enterText(find.byKey(const Key('forum-new-topic-body')),
        'Line one\nline two\n\nBlock two');
    await tester.tap(find.byKey(const Key('forum-submit')));
    await tester.pumpAndSettle();

    expect(repository.createTopicCalls, hasLength(1));
    final call = repository.createTopicCalls.single;
    expect(call['categoryId'], 'cat-1');
    expect(call['title'], 'Pinned rules');
    expect(call['body'], 'Line one\nline two\n\nBlock two');
    expect(created, 'topic-new');
    expect(find.byKey(const Key('forum-compose-error')), findsNothing);
  });

  testWidgets('a failed topic create surfaces the owner copy',
      (tester) async {
    final repository = _FakeForumRepository()
      ..createTopicError = StateError('owner rejected');
    String? created;
    await tester.pumpWidget(_app(
      repository,
      authenticated: true,
      child: ForumNewTopicScreen(
        categoryId: 'cat-1',
        onBack: _noop,
        onSignIn: _noop,
        onCreated: (id) => created = id,
      ),
    ));
    await tester.pumpAndSettle();

    await tester.enterText(
        find.byKey(const Key('forum-new-topic-title')), 'Thread');
    await tester.enterText(
        find.byKey(const Key('forum-new-topic-body')), 'Body text');
    await tester.tap(find.byKey(const Key('forum-submit')));
    await tester.pumpAndSettle();

    expect(find.text('Failed to create topic.'), findsOneWidget);
    expect(created, isNull);
  });

  testWidgets('the reply composer validates then posts under the topic',
      (tester) async {
    final repository = _FakeForumRepository();
    String? created;
    await tester.pumpWidget(_app(
      repository,
      authenticated: true,
      child: ForumReplyScreen(
        topicId: '11111111-1111-4111-8111-111111111111',
        topicTitle: 'Thread one',
        onBack: _noop,
        onSignIn: _noop,
        onCreated: (id) => created = id,
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.text('Replying to: Thread one'), findsOneWidget);

    await tester.tap(find.byKey(const Key('forum-submit')));
    await tester.pump();
    expect(find.text('Please enter your message before posting.'),
        findsOneWidget);
    expect(repository.createReplyCalls, isEmpty);

    await tester.enterText(
        find.byKey(const Key('forum-reply-body')), 'Thanks!\n\nSee you');
    await tester.tap(find.byKey(const Key('forum-submit')));
    await tester.pumpAndSettle();

    expect(repository.createReplyCalls, hasLength(1));
    expect(repository.createReplyCalls.single['topicId'],
        '11111111-1111-4111-8111-111111111111');
    expect(repository.createReplyCalls.single['content'],
        'Thanks!\n\nSee you');
    expect(created, '11111111-1111-4111-8111-111111111111');
  });

  testWidgets('a guest reply submit stops at the session gate',
      (tester) async {
    final repository = _FakeForumRepository();
    String? signIn;
    await tester.pumpWidget(_app(
      repository,
      authenticated: false,
      child: ForumReplyScreen(
        topicId: '11111111-1111-4111-8111-111111111111',
        onBack: _noop,
        onSignIn: () => signIn = 'pressed',
        onCreated: (_) {},
      ),
    ));
    await tester.pumpAndSettle();

    await tester.enterText(
        find.byKey(const Key('forum-reply-body')), 'Hello there');
    await tester.tap(find.byKey(const Key('forum-submit')));
    await tester.pump();

    expect(find.text('Sign in to publish in the forum.'), findsOneWidget);
    await tester.tap(find.byKey(const Key('forum-sign-in')));
    await tester.pump();
    expect(signIn, 'pressed');
    expect(repository.createReplyCalls, isEmpty);
  });

  testWidgets('an open thread offers Reply to this topic with the OP title',
      (tester) async {
    final repository = _FakeForumRepository()
      ..topic = _topic()
      ..replies = const ForumReplyPage(items: <ForumReply>[], nextCursor: null);
    String? replyingTo;
    await tester.pumpWidget(_app(
      repository,
      authenticated: false,
      child: ForumTopicScreen(
        topicId: '11111111-1111-4111-8111-111111111111',
        onBack: _noop,
        onReply: (title) => replyingTo = title,
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.byKey(const Key('forum-reply-to-topic')), findsOneWidget);
    await tester.tap(find.byKey(const Key('forum-reply-to-topic')));
    await tester.pump();
    expect(replyingTo, 'Thread one');
    // The guest never attempts the read receipt.
    expect(repository.markReadCalls, isEmpty);
  });

  testWidgets('a locked thread closes replies with the owner copy',
      (tester) async {
    final repository = _FakeForumRepository()
      ..topic = _topic(isLocked: true)
      ..replies = const ForumReplyPage(items: <ForumReply>[], nextCursor: null);
    await tester.pumpWidget(_app(
      repository,
      child: ForumTopicScreen(
        topicId: '11111111-1111-4111-8111-111111111111',
        onBack: _noop,
        onReply: (_) {},
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.byKey(const Key('forum-reply-to-topic')), findsNothing);
    expect(find.byKey(const Key('forum-replies-closed')), findsOneWidget);
    expect(find.text('New replies are not allowed in this discussion.'),
        findsOneWidget);
  });

  testWidgets('an open thread marks itself read once when signed in',
      (tester) async {
    final repository = _FakeForumRepository()
      ..topic = _topic()
      ..replies = const ForumReplyPage(items: <ForumReply>[], nextCursor: null);
    await tester.pumpWidget(_app(
      repository,
      authenticated: true,
      child: ForumTopicScreen(
        topicId: '11111111-1111-4111-8111-111111111111',
        onBack: _noop,
        onReply: (_) {},
      ),
    ));
    await tester.pumpAndSettle();

    expect(repository.markReadCalls,
        <String>['11111111-1111-4111-8111-111111111111']);
  });

  testWidgets('a failed read receipt stays retryable on the thread',
      (tester) async {
    final repository = _FakeForumRepository()
      ..topic = _topic()
      ..replies = const ForumReplyPage(items: <ForumReply>[], nextCursor: null)
      ..markReadError = StateError('offline');
    await tester.pumpWidget(_app(
      repository,
      authenticated: true,
      child: ForumTopicScreen(
        topicId: '11111111-1111-4111-8111-111111111111',
        onBack: _noop,
        onReply: (_) {},
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.byKey(const Key('forum-read-error')), findsOneWidget);
    expect(find.text('Your read state could not be updated.'), findsOneWidget);
    expect(repository.markReadCalls, hasLength(1));

    // The explicit retry repeats only the failed attempt (the ported web
    // effect ignores automatic repeats for the same topic).
    repository.markReadError = null;
    await tester.tap(find.byKey(const Key('forum-retry-read')));
    await tester.pumpAndSettle();
    expect(repository.markReadCalls, hasLength(2));
    expect(find.byKey(const Key('forum-read-error')), findsNothing);
  });
}
