import 'dart:async';
import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:graphql/client.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';
import 'package:rustok_frontend_mobile/app_shell/storefront_context.dart';
import 'package:rustok_frontend_mobile/data/storefront_catalog_repository.dart';

import 'support/storefront_memory_storage.dart';

void main() {
  const cart = '123e4567-e89b-12d3-a456-426614174000';
  const other = '123e4567-e89b-12d3-a456-426614174001';

  test('cart reads wait for hydration and query the restored ID', () async {
    final storage = MemoryStorefrontStorage();
    final gate = Completer<void>();
    storage.gates['tenant'] = gate;
    storage.values['tenant'] = jsonEncode({'cartId': cart});
    final requests = <Request>[];
    final repository = _repository(storage, requests, (request) async => _cartResponse(cart));
    final lines = repository.cartLines();
    expect(requests, isEmpty);
    expect(repository.cartId, isNull);
    gate.complete();
    expect((await lines).single.title, 'Restored');
    expect(requests.single.variables['id'], cart);
    expect(repository.cartId, cart);
  });

  test('explicit creation reuses an existing cart and does not mint another', () async {
    final storage = MemoryStorefrontStorage();
    storage.values['tenant'] = jsonEncode({'cartId': cart});
    final requests = <Request>[];
    final repository = _repository(storage, requests, (request) async => _cartResponse(cart, lines: []));
    final result = await repository.createCart(const StorefrontCreateCartDraft(locale: 'en'));
    expect(result.cartId, cart);
    expect(result.lines, isEmpty);
    expect(requests, hasLength(1));
    expect(requests.single.variables, {'id': cart});
    expect(storage.writes, isEmpty);
    storage.failWrite = true;
    expect((await repository.createCart(const StorefrontCreateCartDraft(locale: 'en'))).cartId, cart);
  });

  test('concurrent cart creation and add operations share a single creation', () async {
    final storage = MemoryStorefrontStorage();
    final requests = <Request>[];
    final gate = Completer<void>();
    final started = Completer<void>();
    final repository = _repository(storage, requests, (request) async {
      if (request.variables.containsKey('cartId')) return _mutationResponse('addStorefrontCartLineItem', cart);
      if (!started.isCompleted) started.complete();
      await gate.future;
      return _mutationResponse('createStorefrontCart', cart, nested: true, lines: []);
    });
    final first = repository.createCart(const StorefrontCreateCartDraft(locale: 'en'));
    final second = repository.createCart(const StorefrontCreateCartDraft(locale: 'en'));
    final add = repository.addCartLine(const StorefrontAddCartLineDraft(variantId: 'variant'));
    await started.future;
    expect(requests, hasLength(1));
    expect(requests.single.variables['input'], isA<Map<String, dynamic>>());
    gate.complete();
    final results = await Future.wait([first, second, add]);
    expect(results.map((result) => result.cartId), [cart, cart, cart]);
    expect(requests.where((request) => request.variables.containsKey('cartId')), hasLength(1));
    expect(requests.where((request) => !request.variables.containsKey('cartId')), hasLength(1));
    expect(storage.values['tenant'], jsonEncode({'cartId': cart}));
  });

  test('a missing cart only clears its own reference and a stale response reloads the current ID', () async {
    final storage = MemoryStorefrontStorage();
    storage.values['tenant'] = jsonEncode({'cartId': cart});
    final requests = <Request>[];
    final gate = Completer<void>();
    final started = Completer<void>();
    final store = SecureStorefrontCartIdStore(storage: storage, key: 'tenant');
    final repository = _repository(storage, requests, (request) async {
      if (request.variables['id'] == cart) { if (!started.isCompleted) started.complete(); await gate.future; return _cartResponse(null); }
      return _cartResponse(other);
    }, store: store);
    final lines = repository.cartLines();
    await started.future;
    expect(requests.single.variables['id'], cart);
    await store.write(other);
    gate.complete();
    expect((await lines).single.title, 'Restored');
    expect(requests.map((request) => request.variables['id']), [cart, other]);
    expect(store.read(), other);
    expect(storage.values['tenant'], jsonEncode({'cartId': other}));
  });

  test('a stale mutation does not overwrite a replacement cart ID', () async {
    final storage = MemoryStorefrontStorage();
    storage.values['tenant'] = jsonEncode({'cartId': cart});
    final requests = <Request>[];
    final gate = Completer<void>();
    final started = Completer<void>();
    final store = SecureStorefrontCartIdStore(storage: storage, key: 'tenant');
    final repository = _repository(storage, requests, (request) async {
      if (!started.isCompleted) started.complete();
      await gate.future;
      return _mutationResponse('addStorefrontCartLineItem', cart);
    }, store: store);
    final add = repository.addCartLine(const StorefrontAddCartLineDraft(variantId: 'variant'));
    await started.future;
    await store.write(other);
    gate.complete();
    await expectLater(add, throwsStateError);
    expect(store.read(), other);
    expect(storage.values['tenant'], jsonEncode({'cartId': other}));
  });

  test('canonical catalog pages forward page scope and map owner prices without inventing variants', () async {
    final requests = <Request>[];
    final repository = _repository(MemoryStorefrontStorage(), requests, (request) async {
      final page = (request.variables['filter'] as Map<String, dynamic>)['page'] as int;
      return _catalogResponse(page, total: 2, hasNext: page == 1, items: [_catalogItem(page == 1 ? cart : other,
        title: page == 1 ? 'First' : 'Second', handle: page == 1 ? 'first' : 'second')]);
    });
    final first = await repository.catalog(perPage: 1);
    final second = await repository.catalog(page: 2, perPage: 1);
    expect(first.items.single.title, 'First');
    expect(first.items.single.handle, 'first');
    expect(first.items.single.priceLabel, 'From 10 USD');
    expect(first.items.single.badge, 'Sale');
    expect(first.items.single.variantId, isNull);
    expect(first.hasNext, isTrue);
    expect(second.items.single.id, other);
    expect(second.hasNext, isFalse);
    expect(requests.first.variables, {'locale': 'en', 'filter': {'page': 1, 'perPage': 1,
      'sortBy': 'published_at', 'sortDirection': 'desc'}});
    expect((requests.last.variables['filter'] as Map<String, dynamic>)['page'], 2);
  });

  test('catalog rejects malformed page scope and an empty page advertising more', () async {
    final requests = <Request>[];
    final repository = _repository(MemoryStorefrontStorage(), requests, (request) async => _catalogResponse(2, items: []));
    await expectLater(repository.catalog(page: 0), throwsFormatException);
    await expectLater(repository.catalog(perPage: 49), throwsFormatException);
    expect(requests, isEmpty);
    await expectLater(repository.catalog(), throwsFormatException);
    final empty = _repository(MemoryStorefrontStorage(), requests, (request) async => _catalogResponse(1, total: 2, hasNext: true, items: []));
    await expectLater(empty.catalog(), throwsFormatException);
    final missing = _repository(MemoryStorefrontStorage(), requests, (request) async => {'storefrontProductCatalog': {'page': 1}});
    await expectLater(missing.catalog(), throwsFormatException);
  });

  test('product detail distinguishes explicit absence and rejects malformed variant data', () async {
    final requests = <Request>[];
    final repository = _repository(MemoryStorefrontStorage(), requests, (request) async {
      if (request.variables['handle'] == 'missing') return {'storefrontProduct': null};
      if (request.variables['handle'] == 'broken') return {'storefrontProduct': {'id': cart, 'translations': [], 'variants': [
        {'id': other, 'title': 'Option', 'prices': []}]}};
      return {'storefrontProduct': {'id': cart, 'translations': [{'locale': 'en', 'title': 'Product', 'handle': 'product'}],
        'variants': [{'id': other, 'title': 'Option', 'sku': 'SKU', 'inStock': true,
          'prices': [{'currencyCode': 'USD', 'amount': '10'}]}]}};
    });
    expect(await repository.product(handle: 'missing'), isNull);
    await expectLater(repository.product(handle: 'broken'), throwsFormatException);
    final detail = await repository.product(id: cart);
    expect(detail?.title, 'Product');
    expect(detail?.variants.single.id, other);
    expect(detail?.variants.single.priceLabel, '10 USD');
    expect(requests.last.variables, {'locale': 'en', 'id': cart});
  });

  test('a missing backend cart clears the persisted ID and a storage failure never mints a cart', () async {
    final storage = MemoryStorefrontStorage();
    storage.values['tenant'] = jsonEncode({'cartId': cart});
    final requests = <Request>[];
    final repository = _repository(storage, requests, (request) async => request.variables.containsKey('id')
      ? _cartResponse(null) : _mutationResponse('createStorefrontCart', other, nested: true, lines: []));
    expect(await repository.cartLines(), isEmpty);
    expect(storage.values['tenant'], jsonEncode({'cartId': null}));
    final recreated = _repository(storage, requests, (request) async => _mutationResponse('createStorefrontCart', other, nested: true, lines: []));
    storage.failRead = true;
    await expectLater(recreated.createCart(const StorefrontCreateCartDraft()), throwsStateError);
    expect(requests, hasLength(1));
    storage.failRead = false;
    final result = await recreated.createCart(const StorefrontCreateCartDraft());
    expect(result.cartId, other);
    expect(storage.values['tenant'], jsonEncode({'cartId': other}));
  });
}

GraphQlStorefrontCatalogRepository _repository(MemoryStorefrontStorage storage, List<Request> requests,
    Future<Map<String, dynamic>> Function(Request) respond, {SecureStorefrontCartIdStore? store}) {
  final link = Link.function((request, [forward]) async* {
    requests.add(request);
    final payload = await respond(request);
    yield Response(data: payload, response: payload);
  });
  return GraphQlStorefrontCatalogRepository(client: GraphQLClient(cache: GraphQLCache(), link: link), locale: 'en',
    cartIdStore: store ?? SecureStorefrontCartIdStore(storage: storage, key: 'tenant'));
}

Map<String, dynamic> _catalogResponse(int page, {int perPage = 12, int total = 0, bool hasNext = false,
    List<Map<String, dynamic>> items = const []}) => {'storefrontProductCatalog': {'page': page,
      'perPage': perPage, 'total': total, 'hasNext': hasNext, 'items': items}};

Map<String, dynamic> _catalogItem(String id, {required String title, required String handle}) => {
  'id': id, 'title': title, 'handle': handle, 'vendor': 'Vendor', 'productType': 'simple', 'tags': <String>[],
  'priceFrom': {'currencyCode': 'USD', 'amount': '10', 'compareAtAmount': '12', 'onSale': true},
};

Map<String, dynamic> _cartResponse(String? id, {List<Map<String, dynamic>>? lines}) => {
  'storefrontCart': id == null ? null : _cart(id, lines: lines),
};

Map<String, dynamic> _mutationResponse(String root, String id, {bool nested = false, List<Map<String, dynamic>>? lines}) => {
  root: nested ? {'cart': _cart(id, lines: lines)} : _cart(id, lines: lines),
};

Map<String, dynamic> _cart(String id, {List<Map<String, dynamic>>? lines}) => {
  'id': id,
  'lineItems': lines ?? [{'id': 'line', 'productId': 'product', 'variantId': 'variant', 'title': 'Restored',
    'quantity': 1, 'totalPrice': '10', 'currencyCode': 'USD'}],
};
