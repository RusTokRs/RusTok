import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_notifications_mobile/rustok_notifications_mobile.dart';

void main() {
  NotificationItem item({String id = 'n-1', String title = 'Update', NotificationItemState state = NotificationItemState.unread}) =>
      NotificationItem(
        id: id,
        source: 'forum',
        notificationType: 'forum.mention',
        templateKey: 'forum.mention.v1',
        priority: NotificationPriority.normal,
        state: state,
        templateData: {'title': title, 'body': 'Body of $title'},
        createdAt: '2026-07-27T00:00:00+00:00',
      );

  NotificationGroupSummary summary(String key, {int count = 1, int unread = 1}) => NotificationGroupSummary(
    groupKey: key,
    itemCount: count,
    unreadCount: unread,
    latestItem: item(id: '$key-latest', title: 'Latest in $key'),
  );

  Future<void> mount(WidgetTester tester, _Notifications repository, Widget screen) async {
    await tester.pumpWidget(
      ProviderScope(
        overrides: [notificationRepositoryProvider.overrideWithValue(repository)],
        child: MaterialApp(home: Scaffold(body: screen)),
      ),
    );
    await tester.pumpAndSettle();
  }

  testWidgets('inbox shows the unread badge and stops pagination when a cursor repeats', (tester) async {
    final repository = _Notifications()
      ..unread = 3
      ..summaries = NotificationGroupPage(groups: [summary('forum')], nextCursor: 'c1', hasMore: true);
    await mount(tester, repository, NotificationsScreen(onOpenGroup: (_) {}));
    expect(find.text('Latest in forum'), findsOneWidget);
    expect(find.text('3 unread'), findsOneWidget);
    expect(find.byType(RefreshIndicator), findsOneWidget);
    expect(find.text('Load more'), findsOneWidget);

    repository.summaries = NotificationGroupPage(groups: [summary('forum')], nextCursor: 'c1', hasMore: true);
    await tester.tap(find.text('Load more'));
    await tester.pumpAndSettle();
    expect(find.text('Load more'), findsNothing);
    expect(find.text('Latest in forum'), findsOneWidget);
    expect(repository.summaryCursors, [null, 'c1']);
  });

  testWidgets('a failed refresh keeps groups and retries the first page before replacing them', (tester) async {
    final repository = _Notifications()
      ..summaries = NotificationGroupPage(groups: [summary('forum')], nextCursor: 'c1', hasMore: true);
    await mount(tester, repository, NotificationsScreen(onOpenGroup: (_) {}));
    repository.failSummaries = true;
    await tester.drag(find.byType(ListView), const Offset(0, 400));
    await tester.pumpAndSettle();
    expect(find.text('Latest in forum'), findsOneWidget);
    expect(find.text('Notifications are unavailable'), findsOneWidget);

    repository.failSummaries = false;
    repository.summaries = const NotificationGroupPage(groups: [], nextCursor: null, hasMore: false);
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(find.text('Latest in forum'), findsNothing);
    expect(find.text('Your inbox is clear.'), findsOneWidget);
    expect(repository.summaryCursors, [null, null, null]);
  });

  testWidgets('an explicit unauthenticated refresh clears retained groups and offers sign-in', (tester) async {
    final repository = _Notifications()
      ..summaries = NotificationGroupPage(groups: [summary('forum')], nextCursor: null, hasMore: false);
    var signedIn = false;
    await mount(
      tester,
      repository,
      NotificationsScreen(onOpenGroup: (_) {}, onSignIn: () => signedIn = true),
    );
    expect(find.text('Latest in forum'), findsOneWidget);

    repository.summariesFailure = const NotificationAccessException(NotificationAccess.unauthenticated);
    await tester.drag(find.byType(ListView), const Offset(0, 400));
    await tester.pumpAndSettle();
    expect(find.text('Latest in forum'), findsNothing);
    expect(find.text('Sign in to see your notifications.'), findsOneWidget);
    expect(find.text('Retry'), findsNothing);
    await tester.tap(find.text('Sign in'));
    expect(signedIn, isTrue);
  });

  testWidgets('group items paginate with the active state filter and reset on filter change', (tester) async {
    final repository = _Notifications()
      ..items = NotificationGroupItemsPage(items: [item(id: 'n1', title: 'One')], nextCursor: 'i1', hasMore: true);
    await mount(
      tester,
      repository,
      NotificationGroupScreen(groupKey: 'forum', onBack: () {}, onOpenRoute: (_) {}),
    );
    expect(find.text('One'), findsOneWidget);
    expect(repository.itemCalls, [('forum', null, null)]);

    repository.items = NotificationGroupItemsPage(
      items: [item(id: 'n2', title: 'Two', state: NotificationItemState.unread)],
      nextCursor: null,
      hasMore: false,
    );
    await tester.tap(find.text('Unread'));
    await tester.pumpAndSettle();
    expect(find.text('Two'), findsOneWidget);
    expect(find.text('One'), findsNothing);
    expect(repository.itemCalls, [
      ('forum', null, null),
      ('forum', NotificationItemState.unread, null),
    ]);
  });

  testWidgets('group actions report bounded progress with one idempotency key per press', (tester) async {
    final repository = _Notifications()
      ..items = NotificationGroupItemsPage(items: [item(id: 'n1', title: 'One')], nextCursor: null, hasMore: false)
      ..statePage = const NotificationGroupStatePage(
        scanned: 64,
        changed: 12,
        nextCursor: 'more',
        hasMore: true,
      );
    await mount(
      tester,
      repository,
      NotificationGroupScreen(groupKey: 'forum', onBack: () {}, onOpenRoute: (_) {}),
    );

    final gate = Completer<NotificationGroupStatePage>();
    repository.stateGate = gate;
    await tester.tap(find.text('Mark read'));
    await tester.pump();
    expect(
      tester.widget<OutlinedButton>(find.widgetWithText(OutlinedButton, 'Mark read')).onPressed,
      isNull,
    );
    gate.complete(repository.statePage);
    repository.stateGate = null;
    await tester.pumpAndSettle();
    expect(
      find.text(
        'Updated 12 of 64 notifications. More matching items remain; repeat the action after refresh.',
      ),
      findsOneWidget,
    );
    expect(repository.stateKeys, hasLength(1));
    expect(repository.itemCalls.last, ('forum', null, null));

    await tester.tap(find.text('Mark unread'));
    await tester.pumpAndSettle();
    expect(repository.stateKeys, hasLength(2));
    expect(repository.stateKeys.toSet(), hasLength(2), reason: 'each press gets its own idempotency key');

    repository.failState = true;
    await tester.tap(find.text('Archive'));
    await tester.pumpAndSettle();
    expect(find.text('Could not update notifications.'), findsOneWidget);
    expect(find.text('One'), findsOneWidget);
    expect(repository.stateKeys, hasLength(3));
  });

  testWidgets('opening a notification only navigates through an allowed owner route', (tester) async {
    final repository = _Notifications()
      ..items = NotificationGroupItemsPage(items: [item(id: 'n1', title: 'One')], nextCursor: null, hasMore: false);
    final routes = <String>[];
    await mount(
      tester,
      repository,
      NotificationGroupScreen(groupKey: 'forum', onBack: () {}, onOpenRoute: routes.add),
    );

    repository.authorization = const NotificationOpenAuthorization(
      decision: NotificationOpenDecision.allowed,
      route: '/orders/order-1',
    );
    await tester.tap(find.text('One'));
    await tester.pumpAndSettle();
    expect(routes, ['/orders/order-1']);
    expect(repository.opened, ['n1']);

    repository.authorization = const NotificationOpenAuthorization(decision: NotificationOpenDecision.unavailable);
    await tester.tap(find.text('One'));
    await tester.pumpAndSettle();
    expect(routes, ['/orders/order-1']);
    expect(find.text('This notification target is no longer available.'), findsOneWidget);

    repository.failOpen = true;
    await tester.tap(find.text('One'));
    await tester.pumpAndSettle();
    expect(find.text('Could not open this notification.'), findsOneWidget);

    repository.failOpen = false;
    final openGate = Completer<NotificationOpenAuthorization>();
    repository.openGate = openGate;
    await tester.tap(find.text('One'));
    await tester.pump();
    expect(
      tester.widget<ListTile>(find.byType(ListTile).last).onTap,
      isNull,
      reason: 'a second open must not start while one is in flight',
    );
    openGate.complete(const NotificationOpenAuthorization(decision: NotificationOpenDecision.unavailable));
    repository.openGate = null;
    await tester.pumpAndSettle();
    expect(find.text('This notification target is no longer available.'), findsOneWidget);
    expect(repository.opened, ['n1', 'n1', 'n1', 'n1']);
  });
}

class _Notifications implements NotificationRepository {
  int unread = 0;
  bool failUnread = false;
  NotificationGroupPage summaries = const NotificationGroupPage(groups: [], nextCursor: null, hasMore: false);
  bool failSummaries = false;
  Object? summariesFailure;
  NotificationGroupItemsPage items = const NotificationGroupItemsPage(items: [], nextCursor: null, hasMore: false);
  bool failItems = false;
  Object? itemsFailure;
  NotificationGroupStatePage statePage = const NotificationGroupStatePage(
    scanned: 0,
    changed: 0,
    nextCursor: null,
    hasMore: false,
  );
  bool failState = false;
  NotificationOpenAuthorization authorization = const NotificationOpenAuthorization(
    decision: NotificationOpenDecision.unavailable,
  );
  bool failOpen = false;
  Completer<NotificationGroupStatePage>? stateGate;
  Completer<NotificationOpenAuthorization>? openGate;
  final summaryCursors = <String?>[];
  final itemCalls = <(String, NotificationItemState?, String?)>[];
  final stateKeys = <String>[];
  final opened = <String>[];

  @override
  Future<int> unreadCount() async {
    if (failUnread) throw StateError('network');
    return unread;
  }

  @override
  Future<NotificationGroupPage> groupSummaries({String? cursor}) async {
    summaryCursors.add(cursor);
    if (summariesFailure != null) throw summariesFailure!;
    if (failSummaries) throw StateError('network');
    return summaries;
  }

  @override
  Future<NotificationGroupItemsPage> groupItems(
    String groupKey, {
    NotificationItemState? state,
    String? cursor,
  }) async {
    itemCalls.add((groupKey, state, cursor));
    if (itemsFailure != null) throw itemsFailure!;
    if (failItems) throw StateError('network');
    return items;
  }

  @override
  Future<NotificationGroupStatePage> applyGroupState(
    String groupKey,
    NotificationGroupStateAction action, {
    String? cursor,
    required String idempotencyKey,
  }) async {
    stateKeys.add(idempotencyKey);
    final gate = stateGate;
    if (gate != null) return gate.future;
    if (failState) throw StateError('network');
    return statePage;
  }

  @override
  Future<NotificationOpenAuthorization> authorizeOpen(String notificationId) async {
    opened.add(notificationId);
    final gate = openGate;
    if (gate != null) return gate.future;
    if (failOpen) throw StateError('network');
    return authorization;
  }
}
