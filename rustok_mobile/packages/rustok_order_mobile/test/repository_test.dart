import 'package:flutter_test/flutter_test.dart';
import 'package:graphql/client.dart';
import 'package:rustok_order_mobile/rustok_order_mobile.dart';

void main() {
  GraphQlOrderRepository repository(List<Request> requests, Response response) => GraphQlOrderRepository(
    client: GraphQLClient(cache: GraphQLCache(), link: Link.function((request, [forward]) {
      requests.add(request);
      return Stream.value(response);
    })), tenantId: 'tenant',
  );
  Response error(List<GraphQLError> errors) => Response(errors: errors, response: const {});
  GraphQLError code(String code) => GraphQLError(message: 'failure', extensions: {'code': code});
  const order = <String, dynamic>{'id': 'order', 'status': 'pending', 'totalAmount': '10',
    'currencyCode': 'USD', 'lineItems': <dynamic>[]};
  Map<String, dynamic> page({int number = 1, int perPage = 20, int total = 0,
    bool hasNext = false, List<dynamic> items = const []}) => {'page': number, 'perPage': perPage,
    'total': total, 'hasNext': hasNext, 'items': items};
  Response list(String key, Map<String, dynamic> data) => Response(data: {key: data}, response: const {});

  test('storefront and admin methods remain distinct and preserve their selectors', () async {
    final requests = <Request>[];
    final list = repository(requests, Response(data: const {'storefrontOrders': {'items': [order],
      'total': 21, 'page': 2, 'perPage': 20, 'hasNext': false}}, response: const {}));
    expect((await list.storefrontOrders(page: 2, status: 'pending')).items.single.id, 'order');
    expect(requests.single.variables, {'page': 2, 'perPage': 20, 'status': 'pending'});
    final detail = repository(requests, Response(data: const {'storefrontOrder': order}, response: const {}));
    expect((await detail.storefrontOrder('order'))?.id, 'order');
    expect(requests.last.variables, {'id': 'order'});
    final missing = repository(requests, Response(data: const {'storefrontOrder': null}, response: const {}));
    expect(await missing.storefrontOrder('missing'), isNull);
    final admin = repository(requests, Response(data: const {'orders': {'items': [], 'total': 0,
      'page': 1, 'perPage': 20, 'hasNext': false}}, response: const {}));
    expect((await admin.adminOrders()).items, isEmpty);
    expect(requests.last.variables, {'tenantId': 'tenant', 'filter': {'page': 1, 'perPage': 20}});
    final adminDetail = repository(requests, Response(data: const {'order': {'order': order}}, response: const {}));
    expect((await adminDetail.adminOrder('order'))?.id, 'order');
    expect(requests.last.variables, {'tenantId': 'tenant', 'id': 'order'});
  });

  test('both list methods validate echoed pagination and inconsistent flags', () async {
    for (final key in ['storefrontOrders', 'orders']) {
      for (final changes in <Map<String, dynamic>>[
        {'page': 2}, {'page': '1'}, {'page': null},
        {'perPage': 10}, {'perPage': '20'}, {'perPage': null},
        {'total': -1}, {'total': '0'}, {'total': null},
        {'hasNext': 'false'}, {'hasNext': null}, {'items': null}, {'items': [null]},
        {'items': List.generate(21, (_) => order), 'total': 21, 'hasNext': true},
        {'items': [order]}, {'hasNext': true}, {'total': 21, 'hasNext': true},
        {'total': 21}, {'total': 20, 'hasNext': true},
      ]) {
        final payload = page()..addAll(changes);
        final client = repository(<Request>[], list(key, payload));
        final call = key == 'orders' ? client.adminOrders() : client.storefrontOrders();
        await expectLater(call, throwsFormatException, reason: '$key $changes');
      }
      for (final field in ['page', 'perPage', 'total', 'hasNext', 'items']) {
        final client = repository(<Request>[], list(key, page()..remove(field)));
        final call = key == 'orders' ? client.adminOrders() : client.storefrontOrders();
        await expectLater(call, throwsFormatException, reason: '$key missing $field');
      }
      final first = repository(<Request>[], list(key, page(items: [order], total: 21, hasNext: true)));
      final firstPage = await (key == 'orders' ? first.adminOrders() : first.storefrontOrders());
      expect(firstPage.items.single.id, 'order');
      expect(firstPage.total, 21);
      expect(firstPage.hasNext, isTrue);
      final last = repository(<Request>[], list(key, page(number: 2, items: [order], total: 21)));
      final lastPage = await (key == 'orders' ? last.adminOrders(page: 2) : last.storefrontOrders(page: 2));
      expect(lastPage.items.single.id, 'order');
      expect(lastPage.hasNext, isFalse);
      final outside = repository(<Request>[], list(key, page(number: 3, total: 21)));
      final outsidePage = await (key == 'orders' ? outside.adminOrders(page: 3) : outside.storefrontOrders(page: 3));
      expect(outsidePage.items, isEmpty);
      expect(outsidePage.hasNext, isFalse);
      final maximum = repository(<Request>[], list(key, page(number: maxOrderPage)));
      final maximumPage = await (key == 'orders' ? maximum.adminOrders(page: maxOrderPage) : maximum.storefrontOrders(page: maxOrderPage));
      expect(maximumPage.items, isEmpty);
      expect(maximumPage.hasNext, isFalse);
    }
  });

  test('invalid page and detail selectors are rejected before transport', () async {
    final requests = <Request>[];
    final client = repository(requests, Response(data: const {}, response: const {}));
    for (final page in [-1, 0, maxOrderPage + 1]) {
      await expectLater(client.storefrontOrders(page: page), throwsFormatException);
      await expectLater(client.adminOrders(page: page), throwsFormatException);
    }
    await expectLater(client.storefrontOrder('  '), throwsFormatException);
    await expectLater(client.adminOrder(''), throwsFormatException);
    expect(requests, isEmpty);
  });

  test('detail responses must match the requested order for both surfaces', () async {
    final requests = <Request>[];
    final storefront = repository(requests, Response(data: const {'storefrontOrder': order}, response: const {}));
    expect((await storefront.storefrontOrder(' ORDER '))?.id, 'order');
    expect(requests.last.variables, {'id': 'ORDER'});
    await expectLater(storefront.storefrontOrder('different'), throwsFormatException);
    final admin = repository(requests, Response(data: const {'order': {'order': order}}, response: const {}));
    expect((await admin.adminOrder(' ORDER '))?.id, 'order');
    expect(requests.last.variables, {'tenantId': 'tenant', 'id': 'ORDER'});
    await expectLater(admin.adminOrder('different'), throwsFormatException);
    final missing = repository(requests, Response(data: const {'order': null}, response: const {}));
    expect(await missing.adminOrder('missing'), isNull);
    final incomplete = repository(requests, Response(data: const {'order': {}}, response: const {}));
    await expectLater(incomplete.adminOrder('order'), throwsFormatException);
  });

  test('explicit, consistent access codes are mapped for list and detail', () async {
    final guest = repository(<Request>[], error([code('UNAUTHENTICATED'), code('UNAUTHENTICATED')]));
    await expectLater(guest.storefrontOrders(), throwsA(isA<OrderAccessException>()
      .having((failure) => failure.access, 'access', OrderAccess.unauthenticated)));
    await expectLater(guest.storefrontOrder('order'), throwsA(isA<OrderAccessException>()
      .having((failure) => failure.access, 'access', OrderAccess.unauthenticated)));
    final forbidden = repository(<Request>[], error([code('PERMISSION_DENIED')]));
    await expectLater(forbidden.storefrontOrder('order'), throwsA(isA<OrderAccessException>()
      .having((failure) => failure.access, 'access', OrderAccess.permissionDenied)));
    await expectLater(forbidden.adminOrders(), throwsA(isA<OrderAccessException>()
      .having((failure) => failure.access, 'access', OrderAccess.permissionDenied)));
  });

  test('missing, mixed and transport failures stay generic instead of implying guest access', () async {
    for (final errors in [
      [GraphQLError(message: 'Authentication required')],
      [code('INTERNAL_ERROR')],
      [code('UNAUTHENTICATED'), code('INTERNAL_ERROR')],
      [code('PERMISSION_DENIED'), code('UNAUTHENTICATED')],
      [code('UNAUTHENTICATED'), GraphQLError(message: 'unknown')],
    ]) {
      final generic = repository(<Request>[], error(errors));
      await expectLater(generic.storefrontOrder('order'), throwsA(isA<OperationException>()));
    }
    final link = Link.function((request, [forward]) => Stream<Response>.error(Exception('network')));
    final client = GraphQLClient(cache: GraphQLCache(), link: link);
    OperationException? transport;
    try { await GraphQlOrderRepository(client: client).storefrontOrders(); }
    on OperationException catch (error) { transport = error; }
    expect(transport, isNotNull);
    expect(transport!.linkException, isNotNull);
    expect(orderAccessFailure(transport), isNull);
    final failure = OperationException(linkException: transport!.linkException,
      graphqlErrors: [code('UNAUTHENTICATED')]);
    expect(orderAccessFailure(failure), isNull);
    expect(orderAccessFailure(const OrderAccessException(OrderAccess.permissionDenied)), OrderAccess.permissionDenied);
  });

  test('incomplete data is not a missing order', () async {
    final incomplete = repository(<Request>[], Response(data: const {}, response: const {}));
    await expectLater(incomplete.storefrontOrder('order'), throwsFormatException);
    final malformed = repository(<Request>[], Response(data: const {'storefrontOrders': null}, response: const {}));
    await expectLater(malformed.storefrontOrders(), throwsFormatException);
  });
}
