import 'package:flutter_test/flutter_test.dart';
import 'package:graphql/client.dart';
import 'package:rustok_notifications_mobile/rustok_notifications_mobile.dart';

void main() {
  GraphQlNotificationRepository repository(List<Request> requests, Response response) =>
      GraphQlNotificationRepository(
        client: GraphQLClient(
          cache: GraphQLCache(),
          link: Link.function((request, [forward]) {
            requests.add(request);
            return Stream.value(response);
          }),
        ),
      );
  Response error(List<GraphQLError> errors) => Response(errors: errors, response: const {});
  GraphQLError code(String code) => GraphQLError(message: 'failure', extensions: {'code': code});
  Response data(Map<String, dynamic> value) => Response(data: value, response: const {});

  const item = <String, dynamic>{
    'id': '00000000-0000-0000-0000-000000000001',
    'source': 'forum',
    'notificationType': 'forum.mention',
    'templateKey': 'forum.mention.v1',
    'actorId': null,
    'priority': 'NORMAL',
    'state': 'UNREAD',
    'templateData': <dynamic>[
      {'key': 'title', 'value': 'A topic mentioned you'},
      {'key': 'body', 'value': 'Open the topic to review the mention.'},
    ],
    'seenAt': null,
    'readAt': null,
    'archivedAt': null,
    'createdAt': '2026-07-27T00:00:00+00:00',
  };
  Map<String, dynamic> group({String key = 'forum', int count = 2, int unread = 1}) => {
    'groupKey': key,
    'itemCount': count,
    'unreadCount': unread,
    'latestItem': item,
  };
  Map<String, dynamic> page(List<dynamic> groups, {Object? nextCursor = 'next', bool hasMore = true}) =>
      {'groups': groups, 'nextCursor': nextCursor, 'hasMore': hasMore};

  test('queries carry owner wire enums, page sizes and authenticated scope', () async {
    final requests = <Request>[];
    final client = repository(
      requests,
      data(const {
        'notificationInboxUnreadCount': {'unreadCount': 3},
      }),
    );
    expect(await client.unreadCount(), 3);
    expect(requests.single.variables, <String, dynamic>{});

    final summaries = repository(
      requests,
      data({
        'notificationInboxGroupSummaries': page([group()]),
      }),
    );
    final summaryPage = await summaries.groupSummaries(cursor: 'cursor-a');
    expect(summaryPage.groups.single.groupKey, 'forum');
    expect(summaryPage.groups.single.latestItem.displayTitle, 'A topic mentioned you');
    expect(summaryPage.nextCursor, 'next');
    expect(summaryPage.hasMore, isTrue);
    expect(requests.last.variables, {'cursor': 'cursor-a', 'limit': notificationSummaryPageSize});

    final items = repository(
      requests,
      data({
        'notificationInboxGroupItems': {
          'items': [item],
          'nextCursor': null,
          'hasMore': false,
        },
      }),
    );
    final itemPage = await items.groupItems('forum', state: NotificationItemState.unread);
    expect(itemPage.items.single.state, NotificationItemState.unread);
    expect(itemPage.items.single.displayBody, 'Open the topic to review the mention.');
    expect(itemPage.hasMore, isFalse);
    expect(requests.last.variables, {
      'groupKey': 'forum',
      'state': 'UNREAD',
      'cursor': null,
      'limit': notificationItemPageSize,
    });
  });

  test('group state mutation sends the typed action with a bounded idempotency key', () async {
    final requests = <Request>[];
    final client = repository(
      requests,
      data(const {
        'notificationInboxApplyGroupState': {
          'scanned': 64,
          'changed': 12,
          'nextCursor': 'more',
          'hasMore': true,
        },
      }),
    );
    final result = await client.applyGroupState(
      'forum',
      NotificationGroupStateAction.markRead,
      idempotencyKey: 'notifications-mobile-ui-abc-1',
    );
    expect(result.scanned, 64);
    expect(result.changed, 12);
    expect(result.hasMore, isTrue);
    expect(requests.single.variables, {
      'groupKey': 'forum',
      'action': 'MARK_READ',
      'cursor': null,
      'limit': notificationGroupActionPageSize,
      'idempotencyKey': 'notifications-mobile-ui-abc-1',
    });

    await expectLater(
      client.applyGroupState('forum', NotificationGroupStateAction.archive, idempotencyKey: ''),
      throwsFormatException,
    );
    await expectLater(
      client.applyGroupState(
        'forum',
        NotificationGroupStateAction.archive,
        idempotencyKey: List.filled(notificationMaxIdempotencyKeyBytes + 1, 'x').join(),
      ),
      throwsFormatException,
    );
    await expectLater(
      client.applyGroupState('forum', NotificationGroupStateAction.archive, idempotencyKey: 'bad\u0000key'),
      throwsFormatException,
    );
    await expectLater(
      client.applyGroupState('', NotificationGroupStateAction.archive, idempotencyKey: 'key'),
      throwsFormatException,
    );
    expect(requests, hasLength(1), reason: 'invalid commands never reach transport');
  });

  test('open authorization validates the identifier and rejects inconsistent decisions', () async {
    final requests = <Request>[];
    final allowed = repository(
      requests,
      data(const {
        'notificationInboxAuthorizeOpen': {
          'decision': 'ALLOWED',
          'route': '/modules/forum?category=c1&topic=t1',
        },
      }),
    );
    final authorization = await allowed.authorizeOpen('00000000-0000-0000-0000-000000000001');
    expect(authorization.decision, NotificationOpenDecision.allowed);
    expect(authorization.route, '/modules/forum?category=c1&topic=t1');

    final unavailable = repository(
      requests,
      data(const {
        'notificationInboxAuthorizeOpen': {'decision': 'UNAVAILABLE', 'route': null},
      }),
    );
    final denied = await unavailable.authorizeOpen('00000000-0000-0000-0000-000000000001');
    expect(denied.decision, NotificationOpenDecision.unavailable);
    expect(denied.route, isNull);

    await expectLater(allowed.authorizeOpen('not-a-uuid'), throwsFormatException);
    await expectLater(allowed.authorizeOpen(''), throwsFormatException);

    for (final payload in <Map<String, dynamic>>[
      const {'notificationInboxAuthorizeOpen': {'decision': 'ALLOWED'}},
      const {
        'notificationInboxAuthorizeOpen': {'decision': 'UNAVAILABLE', 'route': '/x'},
      },
      const {
        'notificationInboxAuthorizeOpen': {'decision': 'MAYBE', 'route': null},
      },
      const {
        'notificationInboxAuthorizeOpen': {'decision': 'ALLOWED', 'route': ' '},
      },
      const {},
    ]) {
      final broken = repository(<Request>[], data(payload));
      await expectLater(
        broken.authorizeOpen('00000000-0000-0000-0000-000000000001'),
        throwsFormatException,
        reason: '$payload',
      );
    }
  });

  test('incomplete pagination and unknown enums are errors, not empty states', () async {
    for (final payload in <Map<String, dynamic>>[
      const {'notificationInboxGroupSummaries': {'groups': <dynamic>[], 'nextCursor': ' '}},
      const {'notificationInboxGroupSummaries': {'groups': <dynamic>[], 'hasMore': true}},
      const {'notificationInboxGroupSummaries': {'groups': <dynamic>[], 'nextCursor': 7, 'hasMore': true}},
      const {'notificationInboxGroupSummaries': {'groups': <dynamic>[], 'nextCursor': null}},
      const {
        'notificationInboxGroupItems': {'items': <dynamic>[], 'nextCursor': null, 'hasMore': 'false'},
      },
      const {
        'notificationInboxGroupItems': {'items': [null], 'nextCursor': null, 'hasMore': false},
      },
      const {},
    ]) {
      final client = repository(<Request>[], data(payload));
      final call = payload.containsKey('notificationInboxGroupItems')
          ? client.groupItems('forum')
          : client.groupSummaries();
      await expectLater(call, throwsFormatException, reason: '$payload');
    }

    for (final (key, value) in [('priority', 'CRITICAL'), ('state', 'DELETED')]) {
      final brokenItem = Map<String, dynamic>.from(item)..[key] = value;
      final client = repository(
        <Request>[],
        data({
          'notificationInboxGroupItems': {
            'items': [brokenItem],
            'nextCursor': null,
            'hasMore': false,
          },
        }),
      );
      await expectLater(client.groupItems('forum'), throwsFormatException, reason: '$key $value');
    }

    for (final count in [-1, '3', null]) {
      final client = repository(
        <Request>[],
        data({'notificationInboxUnreadCount': {'unreadCount': count}}),
      );
      await expectLater(client.unreadCount(), throwsFormatException, reason: '$count');
    }

    final incomplete = repository(<Request>[], data(const {}));
    await expectLater(incomplete.groupSummaries(), throwsFormatException);
  });

  test('template data maps pairs and presentation falls back to semantic keys', () {
    final rich = NotificationItem.fromJson(item);
    expect(rich.templateData['title'], 'A topic mentioned you');
    expect(rich.displayTitle, 'A topic mentioned you');
    expect(rich.displayBody, 'Open the topic to review the mention.');

    final fallback = NotificationItem.fromJson({
      ...item,
      'templateData': <dynamic>[
        {'key': 'topic_title', 'value': 'Thread'},
      ],
    });
    expect(fallback.displayTitle, 'Thread');
    expect(fallback.displayBody, 'forum.mention.v1');

    final bare = NotificationItem.fromJson({...item, 'templateData': <dynamic>[]});
    expect(bare.displayTitle, 'forum.mention');
    expect(bare.displayBody, 'forum.mention.v1');

    expect(
      () => NotificationItem.fromJson({
        ...item,
        'templateData': <dynamic>[
          {'key': 1, 'value': 'x'},
        ],
      }),
      throwsFormatException,
    );
  });

  test('access failures are distinguished only from unambiguous GraphQL codes', () async {
    final unauthenticated = repository(
      <Request>[],
      error([code('UNAUTHENTICATED')]),
    );
    await expectLater(
      unauthenticated.groupSummaries(),
      throwsA(
        isA<NotificationAccessException>()
            .having((failure) => failure.access, 'access', NotificationAccess.unauthenticated),
      ),
    );

    final forbidden = repository(<Request>[], error([code('PERMISSION_DENIED')]));
    await expectLater(
      forbidden.unreadCount(),
      throwsA(
        isA<NotificationAccessException>()
            .having((failure) => failure.access, 'access', NotificationAccess.permissionDenied),
      ),
    );

    for (final errors in <List<GraphQLError>>[
      [GraphQLError(message: 'Authentication required')],
      [code('INTERNAL_ERROR')],
      [code('UNAUTHENTICATED'), code('INTERNAL_ERROR')],
      [code('PERMISSION_DENIED'), code('UNAUTHENTICATED')],
    ]) {
      final generic = repository(<Request>[], error(errors));
      await expectLater(generic.groupSummaries(), throwsA(isA<OperationException>()));
    }

    final link = Link.function((request, [forward]) => Stream<Response>.error(Exception('network')));
    final transport = GraphQlNotificationRepository(
      client: GraphQLClient(cache: GraphQLCache(), link: link),
    );
    OperationException? failure;
    try {
      await transport.groupSummaries();
    } on OperationException catch (caught) {
      failure = caught;
    }
    expect(failure, isNotNull);
    expect(notificationAccessFailure(failure), isNull);
    expect(
      notificationAccessFailure(const NotificationAccessException(NotificationAccess.permissionDenied)),
      NotificationAccess.permissionDenied,
    );
  });
}
