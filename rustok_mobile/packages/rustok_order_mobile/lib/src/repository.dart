import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:graphql/client.dart';

class OrderLine {
  const OrderLine({required this.id, required this.title, required this.quantity,
    required this.total, required this.currency});
  factory OrderLine.fromJson(Map<String, dynamic> json) {
    final quantity = json['quantity'];
    if (quantity is! int || quantity < 0) throw const FormatException('Order line quantity is invalid');
    return OrderLine(id: _required(json['id'], 'Order line ID'), title: _required(json['title'], 'Order line title', allowEmpty: true),
      quantity: quantity, total: _required(json['totalPrice'], 'Order line total'),
      currency: _required(json['currencyCode'], 'Order line currency'));
  }
  final String id;
  final String title;
  final int quantity;
  final String total;
  final String currency;
}

class OrderSummary {
  const OrderSummary({required this.id, required this.status, required this.total,
    required this.currency, this.createdAt, this.trackingNumber, this.carrier,
    this.lines = const []});
  factory OrderSummary.fromJson(Map<String, dynamic> json) => OrderSummary(
    id: _required(json['id'], 'Order ID').trim(), status: _required(json['status'], 'Order status'),
    total: _required(json['totalAmount'], 'Order total'), currency: _required(json['currencyCode'], 'Order currency'),
    createdAt: _optional(json['createdAt']),
    trackingNumber: _optional(json['trackingNumber']), carrier: _optional(json['carrier']),
    lines: _items(json['lineItems']).map(OrderLine.fromJson).toList(),
  );
  final String id;
  final String status;
  final String total;
  final String currency;
  final String? createdAt;
  final String? trackingNumber;
  final String? carrier;
  final List<OrderLine> lines;
}

const orderPageSize = 20;
// The GraphQL page variable is Int (signed 32-bit).
const maxOrderPage = 0x7fffffff;

class OrderPage {
  const OrderPage({required this.items, required this.total, required this.hasNext});
  final List<OrderSummary> items;
  final int total;
  final bool hasNext;
}

enum OrderAccess { unauthenticated, permissionDenied }

class OrderAccessException implements Exception {
  const OrderAccessException(this.access);
  final OrderAccess access;
  @override
  String toString() => 'Order access: ${access.name}';
}

/// Only unambiguous GraphQL access errors are actionable; link or mixed
/// failures remain ordinary retryable errors.
OrderAccess? orderAccessFailure(Object? error) {
  if (error is OrderAccessException) return error.access;
  if (error is! OperationException || error.linkException != null || error.graphqlErrors.isEmpty) return null;
  OrderAccess? access;
  for (final failure in error.graphqlErrors) {
    final current = switch (failure.extensions?['code']) {
      'UNAUTHENTICATED' => OrderAccess.unauthenticated,
      'PERMISSION_DENIED' => OrderAccess.permissionDenied,
      _ => null,
    };
    if (current == null || (access != null && access != current)) return null;
    access = current;
  }
  return access;
}

abstract interface class OrderRepository {
  Future<OrderPage> storefrontOrders({int page = 1, String? status});
  Future<OrderSummary?> storefrontOrder(String id);
  Future<OrderPage> adminOrders({int page = 1, String? status});
  Future<OrderSummary?> adminOrder(String id);
}

final orderRepositoryProvider = Provider<OrderRepository>((ref) => throw StateError(
  'The host must provide the Order repository and effective context.',
));

const _orderFields = '''id status currencyCode totalAmount trackingNumber carrier createdAt
  lineItems { id title quantity totalPrice currencyCode }''';

const mobileStorefrontOrdersQuery = '''query MobileStorefrontOrders(\$page: Int, \$perPage: Int, \$status: String) {
  storefrontOrders(page: \$page, perPage: \$perPage, status: \$status) {
    total page perPage hasNext items { $_orderFields }
  }
}''';

const mobileStorefrontOrderQuery = '''query MobileStorefrontOrder(\$id: UUID!) {
  storefrontOrder(id: \$id) { $_orderFields }
}''';

const mobileAdminOrdersQuery = '''query MobileAdminOrders(\$tenantId: UUID!, \$filter: OrdersFilter) {
  orders(tenantId: \$tenantId, filter: \$filter) {
    total page perPage hasNext items { $_orderFields }
  }
}''';

const mobileAdminOrderQuery = '''query MobileAdminOrder(\$tenantId: UUID!, \$id: UUID!) {
  order(tenantId: \$tenantId, id: \$id) { order { $_orderFields } }
}''';

class GraphQlOrderRepository implements OrderRepository {
  GraphQlOrderRepository({required this.client, this.tenantId, this.resolveTenantId});
  final GraphQLClient client;
  final String? tenantId;
  final Future<String> Function()? resolveTenantId;

  @override
  Future<OrderPage> storefrontOrders({int page = 1, String? status}) async {
    _validatePage(page);
    final data = await _query(mobileStorefrontOrdersQuery, {'page': page, 'perPage': orderPageSize,
      if (status != null) 'status': status});
    return _page(data['storefrontOrders'], page);
  }

  @override
  Future<OrderSummary?> storefrontOrder(String id) async {
    final subject = _orderId(id);
    final data = await _query(mobileStorefrontOrderQuery, {'id': subject});
    if (!data.containsKey('storefrontOrder')) throw const FormatException('Storefront order response is incomplete');
    if (data['storefrontOrder'] == null) return null;
    return _matchingOrder(_object(data['storefrontOrder'], 'storefrontOrder'), subject);
  }

  @override
  Future<OrderPage> adminOrders({int page = 1, String? status}) async {
    _validatePage(page);
    final data = await _query(mobileAdminOrdersQuery, {'tenantId': await _tenantId(),
      'filter': <String, dynamic>{'page': page, 'perPage': orderPageSize, if (status != null) 'status': status}});
    return _page(data['orders'], page);
  }

  @override
  Future<OrderSummary?> adminOrder(String id) async {
    final subject = _orderId(id);
    final data = await _query(mobileAdminOrderQuery, {'tenantId': await _tenantId(), 'id': subject});
    if (!data.containsKey('order')) throw const FormatException('Operator order response is incomplete');
    if (data['order'] == null) return null;
    final envelope = _object(data['order'], 'order');
    return _matchingOrder(_object(envelope['order'], 'order.order'), subject);
  }

  Future<String> _tenantId() async {
    final id = tenantId ?? await resolveTenantId?.call();
    if (id == null || id.trim().isEmpty) throw StateError('A tenant ID is required for operator orders.');
    return id;
  }

  Future<Map<String, dynamic>> _query(String document, Map<String, dynamic> variables) async {
    final result = await client.query(QueryOptions(document: gql(document), variables: variables,
      fetchPolicy: FetchPolicy.networkOnly));
    final exception = result.exception;
    if (exception != null) {
      final access = orderAccessFailure(exception);
      if (access != null) throw OrderAccessException(access);
      throw exception;
    }
    return _object(result.data, 'GraphQL response');
  }
}

void _validatePage(int page) {
  if (page < 1 || page > maxOrderPage) throw const FormatException('Order page is invalid');
}

String _orderId(String id) {
  final subject = id.trim();
  if (subject.isEmpty) throw const FormatException('Order ID is required');
  return subject;
}

OrderSummary _matchingOrder(Map<String, dynamic> payload, String subject) {
  final order = OrderSummary.fromJson(payload);
  if (order.id.toLowerCase() != subject.toLowerCase()) throw const FormatException('Order response does not match the selector');
  return order;
}

OrderPage _page(Object? value, int requestedPage) {
  final payload = _object(value, 'orders');
  final receivedPage = payload['page'];
  final receivedPerPage = payload['perPage'];
  final total = payload['total'];
  final hasNext = payload['hasNext'];
  final items = _items(payload['items']);
  if (receivedPage is! int || receivedPage != requestedPage || receivedPerPage is! int || receivedPerPage != orderPageSize ||
      total is! int || total < 0 || hasNext is! bool) throw const FormatException('Order pagination is invalid');
  if (items.length > orderPageSize || (total == 0 && (items.isNotEmpty || hasNext)) ||
      (hasNext && items.isEmpty) || hasNext != (requestedPage * orderPageSize < total)) {
    throw const FormatException('Order pagination is inconsistent');
  }
  return OrderPage(items: items.map(OrderSummary.fromJson).toList(), total: total, hasNext: hasNext);
}
String _required(Object? value, String name, {bool allowEmpty = false}) {
  if (value is String && (allowEmpty || value.trim().isNotEmpty)) return value;
  throw FormatException('$name response is invalid');
}
String? _optional(Object? value) => value is String && value.isNotEmpty ? value : null;
Map<String, dynamic> _object(Object? value, String name) {
  if (value is Map<String, dynamic>) return value;
  throw FormatException('$name response is invalid');
}
List<Map<String, dynamic>> _items(Object? value) {
  if (value is List && value.every((item) => item is Map<String, dynamic>)) {
    return value.cast<Map<String, dynamic>>();
  }
  throw const FormatException('Order collection response is invalid');
}
