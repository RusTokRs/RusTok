import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:graphql/client.dart';

/// Wire values match the owner GraphQL enums in
/// `crates/modules/rustok-notifications/src/graphql.rs`
/// (`GqlNotificationInboxItemState`, `GqlNotificationInboxPriority`,
/// `GqlNotificationInboxGroupStateAction`), which serialize as
/// SCREAMING_SNAKE_CASE.
enum NotificationItemState {
  unread('UNREAD'),
  seen('SEEN'),
  read('READ'),
  archived('ARCHIVED');

  const NotificationItemState(this.wire);
  final String wire;

  static NotificationItemState? tryParse(String raw) {
    for (final value in NotificationItemState.values) {
      if (value.wire == raw) return value;
    }
    return null;
  }
}

enum NotificationPriority {
  low('LOW'),
  normal('NORMAL'),
  high('HIGH'),
  urgent('URGENT');

  const NotificationPriority(this.wire);
  final String wire;

  static NotificationPriority? tryParse(String raw) {
    for (final value in NotificationPriority.values) {
      if (value.wire == raw) return value;
    }
    return null;
  }
}

enum NotificationGroupStateAction {
  markRead('MARK_READ'),
  markUnread('MARK_UNREAD'),
  archive('ARCHIVE');

  const NotificationGroupStateAction(this.wire);
  final String wire;
}

/// Owner page sizes from `storefront/src/ui/leptos.rs`.
const notificationSummaryPageSize = 20;
const notificationItemPageSize = 20;
const notificationGroupActionPageSize = 64;

/// Mirrors owner `parse_idempotency_key` (`MAX_IDEMPOTENCY_KEY_BYTES = 128`).
const notificationMaxIdempotencyKeyBytes = 128;

enum NotificationAccess { unauthenticated, permissionDenied }

class NotificationAccessException implements Exception {
  const NotificationAccessException(this.access);
  final NotificationAccess access;
  @override
  String toString() => 'Notification access: ${access.name}';
}

/// Only unambiguous GraphQL access errors are actionable; link or mixed
/// failures remain ordinary retryable errors.
NotificationAccess? notificationAccessFailure(Object? error) {
  if (error is NotificationAccessException) return error.access;
  if (error is! OperationException || error.linkException != null || error.graphqlErrors.isEmpty) return null;
  NotificationAccess? access;
  for (final failure in error.graphqlErrors) {
    final current = switch (failure.extensions?['code']) {
      'UNAUTHENTICATED' => NotificationAccess.unauthenticated,
      'PERMISSION_DENIED' => NotificationAccess.permissionDenied,
      _ => null,
    };
    if (current == null || (access != null && access != current)) return null;
    access = current;
  }
  return access;
}

class NotificationItem {
  const NotificationItem({
    required this.id,
    required this.source,
    required this.notificationType,
    required this.templateKey,
    this.actorId,
    required this.priority,
    required this.state,
    required this.templateData,
    this.seenAt,
    this.readAt,
    this.archivedAt,
    required this.createdAt,
  });

  factory NotificationItem.fromJson(Map<String, dynamic> json) => NotificationItem(
    id: _required(json['id'], 'Notification ID'),
    source: _required(json['source'], 'Notification source'),
    notificationType: _required(json['notificationType'], 'Notification type'),
    templateKey: _required(json['templateKey'], 'Notification template key'),
    actorId: _optional(json['actorId']),
    priority: _priority(json['priority']),
    state: _state(json['state']),
    templateData: _templateData(json['templateData']),
    seenAt: _optional(json['seenAt']),
    readAt: _optional(json['readAt']),
    archivedAt: _optional(json['archivedAt']),
    createdAt: _required(json['createdAt'], 'Notification creation time'),
  );

  final String id;
  final String source;
  final String notificationType;
  final String templateKey;
  final String? actorId;
  final NotificationPriority priority;
  final NotificationItemState state;
  final Map<String, String> templateData;
  final String? seenAt;
  final String? readAt;
  final String? archivedAt;
  final String createdAt;

  /// Presentation fallbacks mirror `NotificationStorefrontItem::display_title`
  /// in `crates/modules/rustok-notifications/storefront/src/core.rs`.
  String get displayTitle =>
      templateData['title'] ??
      templateData['topic_title'] ??
      templateData['subject'] ??
      notificationType;

  String get displayBody =>
      templateData['body'] ??
      templateData['message'] ??
      templateData['summary'] ??
      templateKey;
}

class NotificationGroupSummary {
  const NotificationGroupSummary({
    required this.groupKey,
    required this.itemCount,
    required this.unreadCount,
    required this.latestItem,
  });

  factory NotificationGroupSummary.fromJson(Map<String, dynamic> json) => NotificationGroupSummary(
    groupKey: _required(json['groupKey'], 'Notification group key'),
    itemCount: _count(json['itemCount'], 'Notification group item count'),
    unreadCount: _count(json['unreadCount'], 'Notification group unread count'),
    latestItem: NotificationItem.fromJson(_object(json['latestItem'], 'Notification group latest item')),
  );

  final String groupKey;
  final int itemCount;
  final int unreadCount;
  final NotificationItem latestItem;
}

class NotificationGroupPage {
  const NotificationGroupPage({required this.groups, this.nextCursor, required this.hasMore});
  final List<NotificationGroupSummary> groups;
  final String? nextCursor;
  final bool hasMore;
}

class NotificationGroupItemsPage {
  const NotificationGroupItemsPage({required this.items, this.nextCursor, required this.hasMore});
  final List<NotificationItem> items;
  final String? nextCursor;
  final bool hasMore;
}

class NotificationGroupStatePage {
  const NotificationGroupStatePage({required this.scanned, required this.changed, this.nextCursor, required this.hasMore});
  final int scanned;
  final int changed;
  final String? nextCursor;
  final bool hasMore;
}

enum NotificationOpenDecision { allowed, unavailable }

class NotificationOpenAuthorization {
  const NotificationOpenAuthorization({required this.decision, this.route});
  final NotificationOpenDecision decision;
  final String? route;
}

abstract interface class NotificationRepository {
  Future<int> unreadCount();
  Future<NotificationGroupPage> groupSummaries({String? cursor});
  Future<NotificationGroupItemsPage> groupItems(String groupKey, {NotificationItemState? state, String? cursor});
  Future<NotificationGroupStatePage> applyGroupState(
    String groupKey,
    NotificationGroupStateAction action, {
    String? cursor,
    required String idempotencyKey,
  });
  Future<NotificationOpenAuthorization> authorizeOpen(String notificationId);
}

final notificationRepositoryProvider = Provider<NotificationRepository>((ref) => throw StateError(
  'The host must provide the Notification repository and authenticated session context.',
));

const mobileNotificationUnreadCountQuery = r'''
query MobileNotificationUnreadCount {
  notificationInboxUnreadCount { unreadCount }
}''';

const mobileNotificationGroupSummariesQuery = r'''
query MobileNotificationGroupSummaries($cursor: String, $limit: Int) {
  notificationInboxGroupSummaries(cursor: $cursor, limit: $limit) {
    groups {
      groupKey itemCount unreadCount
      latestItem {
        id source notificationType templateKey actorId priority state
        templateData { key value }
        seenAt readAt archivedAt createdAt
      }
    }
    nextCursor hasMore
  }
}''';

const mobileNotificationGroupItemsQuery = r'''
query MobileNotificationGroupItems(
  $groupKey: String!,
  $state: NotificationInboxItemState,
  $cursor: String,
  $limit: Int
) {
  notificationInboxGroupItems(groupKey: $groupKey, state: $state, cursor: $cursor, limit: $limit) {
    items {
      id source notificationType templateKey actorId priority state
      templateData { key value }
      seenAt readAt archivedAt createdAt
    }
    nextCursor hasMore
  }
}''';

const mobileNotificationApplyGroupStateMutation = r'''
mutation MobileNotificationApplyGroupState(
  $groupKey: String!,
  $action: NotificationInboxGroupStateAction!,
  $cursor: String,
  $limit: Int,
  $idempotencyKey: String!
) {
  notificationInboxApplyGroupState(
    groupKey: $groupKey,
    action: $action,
    cursor: $cursor,
    limit: $limit,
    idempotencyKey: $idempotencyKey
  ) {
    scanned changed nextCursor hasMore
  }
}''';

const mobileNotificationAuthorizeOpenQuery = r'''
query MobileNotificationAuthorizeOpen($notificationId: String!) {
  notificationInboxAuthorizeOpen(notificationId: $notificationId) { decision route }
}''';

class GraphQlNotificationRepository implements NotificationRepository {
  GraphQlNotificationRepository({required this.client});

  final GraphQLClient client;

  @override
  Future<int> unreadCount() async {
    final data = await _query(mobileNotificationUnreadCountQuery, const {});
    final payload = _object(data['notificationInboxUnreadCount'], 'notificationInboxUnreadCount');
    return _count(payload['unreadCount'], 'Notification unread count');
  }

  @override
  Future<NotificationGroupPage> groupSummaries({String? cursor}) async {
    final data = await _query(mobileNotificationGroupSummariesQuery, {
      'cursor': cursor,
      'limit': notificationSummaryPageSize,
    });
    final payload = _object(data['notificationInboxGroupSummaries'], 'notificationInboxGroupSummaries');
    return NotificationGroupPage(
      groups: _items(payload['groups']).map(NotificationGroupSummary.fromJson).toList(),
      nextCursor: _nextCursor(payload, 'Notification group summaries'),
      hasMore: _hasMore(payload, 'Notification group summaries'),
    );
  }

  @override
  Future<NotificationGroupItemsPage> groupItems(
    String groupKey, {
    NotificationItemState? state,
    String? cursor,
  }) async {
    if (groupKey.isEmpty) throw const FormatException('Notification group key is required');
    final data = await _query(mobileNotificationGroupItemsQuery, {
      'groupKey': groupKey,
      'state': state?.wire,
      'cursor': cursor,
      'limit': notificationItemPageSize,
    });
    final payload = _object(data['notificationInboxGroupItems'], 'notificationInboxGroupItems');
    return NotificationGroupItemsPage(
      items: _items(payload['items']).map(NotificationItem.fromJson).toList(),
      nextCursor: _nextCursor(payload, 'Notification group items'),
      hasMore: _hasMore(payload, 'Notification group items'),
    );
  }

  @override
  Future<NotificationGroupStatePage> applyGroupState(
    String groupKey,
    NotificationGroupStateAction action, {
    String? cursor,
    required String idempotencyKey,
  }) async {
    if (groupKey.isEmpty) throw const FormatException('Notification group key is required');
    _validateIdempotencyKey(idempotencyKey);
    final data = await _mutation(mobileNotificationApplyGroupStateMutation, {
      'groupKey': groupKey,
      'action': action.wire,
      'cursor': cursor,
      'limit': notificationGroupActionPageSize,
      'idempotencyKey': idempotencyKey,
    });
    final payload = _object(data['notificationInboxApplyGroupState'], 'notificationInboxApplyGroupState');
    return NotificationGroupStatePage(
      scanned: _count(payload['scanned'], 'Notification group state scanned count'),
      changed: _count(payload['changed'], 'Notification group state changed count'),
      nextCursor: _nextCursor(payload, 'Notification group state'),
      hasMore: _hasMore(payload, 'Notification group state'),
    );
  }

  @override
  Future<NotificationOpenAuthorization> authorizeOpen(String notificationId) async {
    if (!_uuid.hasMatch(notificationId)) {
      throw const FormatException('Notification identifier is invalid');
    }
    final data = await _query(mobileNotificationAuthorizeOpenQuery, {'notificationId': notificationId});
    final payload = _object(data['notificationInboxAuthorizeOpen'], 'notificationInboxAuthorizeOpen');
    final decision = payload['decision'];
    final route = payload['route'];
    if (route != null && (route is! String || route.isEmpty || route.trim() != route)) {
      throw const FormatException('Notification open route is invalid');
    }
    return switch (decision) {
      'ALLOWED' when route is String => NotificationOpenAuthorization(
        decision: NotificationOpenDecision.allowed,
        route: route,
      ),
      'UNAVAILABLE' when route == null =>
        const NotificationOpenAuthorization(decision: NotificationOpenDecision.unavailable),
      _ => throw const FormatException('Notification open decision is invalid'),
    };
  }

  static final _uuid = RegExp(
    r'^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$',
  );

  Future<Map<String, dynamic>> _query(String document, Map<String, dynamic> variables) =>
      _read(client.query(QueryOptions(document: gql(document), variables: variables, fetchPolicy: FetchPolicy.networkOnly)));

  Future<Map<String, dynamic>> _mutation(String document, Map<String, dynamic> variables) =>
      _read(client.mutate(MutationOptions(document: gql(document), variables: variables)));

  Future<Map<String, dynamic>> _read(Future<QueryResult> pending) async {
    final result = await pending;
    final exception = result.exception;
    if (exception != null) {
      final access = notificationAccessFailure(exception);
      if (access != null) throw NotificationAccessException(access);
      throw exception;
    }
    return _object(result.data, 'GraphQL response');
  }
}

void _validateIdempotencyKey(String value) {
  if (value.isEmpty ||
      value.length > notificationMaxIdempotencyKeyBytes ||
      value.codeUnits.any((unit) => unit < 0x20 || unit == 0x7f)) {
    throw const FormatException('Notification idempotency key is invalid');
  }
}

String _required(Object? value, String name, {bool allowEmpty = false}) {
  if (value is String && (allowEmpty || value.trim().isNotEmpty)) return value;
  throw FormatException('$name response is invalid');
}

String? _optional(Object? value) => value is String && value.trim().isNotEmpty ? value.trim() : null;

int _count(Object? value, String name) {
  if (value is int && value >= 0) return value;
  throw FormatException('$name response is invalid');
}

NotificationPriority _priority(Object? value) {
  if (value is String) {
    final parsed = NotificationPriority.tryParse(value);
    if (parsed != null) return parsed;
  }
  throw const FormatException('Notification priority response is invalid');
}

NotificationItemState _state(Object? value) {
  if (value is String) {
    final parsed = NotificationItemState.tryParse(value);
    if (parsed != null) return parsed;
  }
  throw const FormatException('Notification item state response is invalid');
}

Map<String, String> _templateData(Object? value) {
  if (value is! List) throw const FormatException('Notification template data response is invalid');
  final data = <String, String>{};
  for (final entry in value) {
    final pair = _object(entry, 'Notification template data entry');
    final key = pair['key'];
    final fieldValue = pair['value'];
    if (key is! String || fieldValue is! String) {
      throw const FormatException('Notification template data entry is invalid');
    }
    data[key] = fieldValue;
  }
  return data;
}

String? _nextCursor(Map<String, dynamic> payload, String name) {
  if (!payload.containsKey('nextCursor')) throw FormatException('$name pagination response is incomplete');
  final cursor = payload['nextCursor'];
  if (cursor == null) return null;
  if (cursor is! String || cursor.isEmpty || cursor.trim() != cursor) {
    throw FormatException('$name pagination cursor is invalid');
  }
  return cursor;
}

bool _hasMore(Map<String, dynamic> payload, String name) {
  final value = payload['hasMore'];
  if (value is! bool) throw FormatException('$name pagination response is incomplete');
  return value;
}

Map<String, dynamic> _object(Object? value, String name) {
  if (value is Map<String, dynamic>) return value;
  throw FormatException('$name response is invalid');
}

List<Map<String, dynamic>> _items(Object? value) {
  if (value is List && value.every((item) => item is Map<String, dynamic>)) {
    return value.cast<Map<String, dynamic>>();
  }
  throw const FormatException('Notification collection response is invalid');
}
