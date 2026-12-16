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
    expect(requests.first.variables, {'locale': 'en', 'brandId': null, 'filter': {'page': 1, 'perPage': 1,
      'categoryId': null, 'sortBy': 'published_at', 'sortDirection': 'desc'}});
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

  test('brand directory maps the owner projection and keeps failure distinct from empty', () async {
    final requests = <Request>[];
    final repository = _repository(MemoryStorefrontStorage(), requests, (request) async => {
      'brands': {'items': [
        {'id': cart, 'slug': 'acme', 'name': 'Acme', 'description': 'Maker',
          'websiteUrl': 'https://acme.test', 'logoImage': {'url': 'https://cdn.test/acme.png'}},
        {'id': other, 'slug': 'globex', 'name': 'Globex', 'description': null,
          'websiteUrl': null, 'logoImage': null},
      ]}
    });
    final brands = await repository.brands();
    expect(brands, hasLength(2));
    expect(brands.single.name, 'Acme');
    expect(brands.single.logoUrl, 'https://cdn.test/acme.png');
    expect(brands.last.websiteUrl, isNull);
    expect(requests.single.variables, {'locale': 'en'});

    final broken = _repository(MemoryStorefrontStorage(), requests, (request) async => {'brands': {'items': 'nope'}});
    await expectLater(broken.brands(), throwsFormatException);
    final incomplete = _repository(MemoryStorefrontStorage(), requests, (request) async => <String, dynamic>{});
    await expectLater(incomplete.brands(), throwsFormatException);
  });

  test('brand detail mirrors web: null and inactive are absence, malformed fails', () async {
    final requests = <Request>[];
    final repository = _repository(MemoryStorefrontStorage(), requests, (request) async {
      switch (request.variables['slug']) {
        case 'missing':
          return {'brandBySlug': null};
        case 'inactive':
          return {'brandBySlug': {'id': cart, 'slug': 'inactive', 'name': 'Off', 'isActive': false}};
        case 'broken':
          return {'brandBySlug': {'id': cart, 'slug': 'broken', 'name': 'Broken'}};
        default:
          return {'brandBySlug': {'id': cart, 'slug': 'acme', 'name': 'Acme', 'description': 'Maker',
            'websiteUrl': 'https://acme.test', 'isActive': true, 'logoImage': {'url': 'https://cdn.test/a.png'}}};
      }
    });
    expect(await repository.brand('missing'), isNull);
    expect(await repository.brand('inactive'), isNull);
    await expectLater(repository.brand('broken'), throwsFormatException);
    final brand = await repository.brand('acme');
    expect(brand?.name, 'Acme');
    expect(brand?.isActive, isTrue);
    expect(brand?.logoUrl, 'https://cdn.test/a.png');
    expect(requests.last.variables, {'slug': 'acme', 'locale': 'en'});
    await expectLater(repository.brand(''), throwsFormatException);
  });

  test('brand directory hides on absence, validates shape and admits canonical rows only', () async {
    const third = '123e4567-e89b-12d3-a456-426614174002';
    const nil = '00000000-0000-0000-0000-000000000000';
    final requests = <Request>[];
    final repository = _repository(MemoryStorefrontStorage(), requests, (request) async {
      final search = request.variables['search'];
      if (search == 'disabled') return {'storefrontCatalogBrands': null};
      if (search == 'broken') return {'storefrontCatalogBrands': {'entries': 'nope', 'hasMore': false}};
      if (search == 'acme') {
        return {
          'storefrontCatalogBrands': {
            'entries': [
              {'id': cart, 'name': ' Acme '},
              // A duplicate id cancels the row entirely (web's null-overwrite).
              {'id': cart, 'name': 'Duplicate'},
              {'id': other, 'name': '   '},
              {'id': 'not-a-uuid', 'name': 'Bad'},
              {'id': nil, 'name': 'Nil'},
              {'id': third, 'name': 'Globex'},
            ],
            'hasMore': true,
          }
        };
      }
      return {'storefrontCatalogBrands': {'entries': [], 'hasMore': false}};
    });

    expect(await repository.brandDirectory(search: 'disabled'), isNull);
    await expectLater(repository.brandDirectory(search: 'broken'), throwsFormatException);
    final directory = await repository.brandDirectory(search: 'acme');
    expect(directory!.entries, hasLength(1));
    expect(directory.entries.single.name, 'Globex');
    expect(directory.hasMore, isTrue);
    expect(requests.last.variables, {'locale': 'en', 'search': 'acme'});
    final empty = await repository.brandDirectory();
    expect(empty!.entries, isEmpty);
    expect(empty.hasMore, isFalse);
    expect(requests.last.variables, {'locale': 'en', 'search': null});
  });

  test('brand id and search parsing mirror the web admission rules', () {
    expect(parseStorefrontBrandId('123E4567-E89B-12D3-A456-426614174000'),
      '123e4567-e89b-12d3-a456-426614174000');
    expect(parseStorefrontBrandId('00000000-0000-0000-0000-000000000000'), isNull);
    expect(parseStorefrontBrandId('short'), isNull);
    expect(parseStorefrontBrandId(null), isNull);
    expect(parseStorefrontBrandSearch('  acme  '), 'acme');
    expect(parseStorefrontBrandSearch('a\u0007b'), '');
    expect(parseStorefrontBrandSearch('x' * 128), 'x' * 128);
    expect(parseStorefrontBrandSearch(List.filled(129, 'x').join()), '');
    expect(parseStorefrontBrandSearch(null), '');
  });

  test('brand-scoped catalog pages forward the brandId variable', () async {
    final requests = <Request>[];
    final repository = _repository(MemoryStorefrontStorage(), requests, (request) async {
      expect(request.variables['brandId'], cart);
      final page = (request.variables['filter'] as Map<String, dynamic>)['page'] as int;
      return _catalogResponse(page, perPage: 24, total: 1, hasNext: false,
        items: [_catalogItem(other, title: 'By Acme', handle: 'by-acme')]);
    });
    final result = await repository.catalog(page: 1, perPage: 24, brandId: cart);
    expect(result.items.single.title, 'By Acme');
    expect(result.perPage, 24);
    await expectLater(repository.catalog(brandId: ' '), throwsFormatException);
  });

  test('category pages carry their authored category into the catalog filter', () async {
    final requests = <Request>[];
    final repository = _repository(MemoryStorefrontStorage(), requests, (request) async =>
        _catalogResponse(1, total: 1, items: [_catalogItem(cart, title: 'Geared', handle: 'geared')]));
    final result = await repository.categoryCatalog(
        categoryId: ' 42010000-0000-4000-8000-000000000001  ');
    expect(result.items.single.title, 'Geared');
    final filter = requests.single.variables['filter'] as Map<String, dynamic>;
    expect(filter['categoryId'], '42010000-0000-4000-8000-000000000001');
    expect(filter['sortBy'], 'published_at');
    expect(filter['sortDirection'], 'desc');

    // A blank category is the plain catalog read, never a filtered one.
    await repository.categoryCatalog(categoryId: ' ');
    expect((requests.last.variables['filter'] as Map<String, dynamic>)['categoryId'], isNull);
    expect(requests, hasLength(2));
  });

  test('shop categories read the preview directory query', () async {
    final requests = <Request>[];
    final repository = _repository(MemoryStorefrontStorage(), requests, (request) async => {
      'storefrontCatalogSearchOptions': {
        'categoryOptions': [
          {
            'value': '42010000-0000-4000-8000-000000000001',
            'name': '  Gear  ',
            'label': 'Fallback',
            'parentId': null,
            'imageUrl': null,
          },
        ],
      },
    });

    final options = await repository.shopCategoryOptions();
    expect(options.single.value, '42010000-0000-4000-8000-000000000001');
    expect(options.single.name, 'Gear');
    expect(options.single.label, 'Fallback');
    expect(options.single.parentId, isNull);
    expect(requests.single.variables, {'locale': 'en'});

    // A failed read is distinct from an empty directory.
    final failing = _repository(
      MemoryStorefrontStorage(),
      <Request>[],
      (request) async => {'unexpected': true},
    );
    await expectLater(failing.shopCategoryOptions(), throwsFormatException);
  });

  test('product detail admits exactly one valid primary brand and rejects near misses', () async {
    final requests = <Request>[];
    Map<String, dynamic> payload({List<Map<String, dynamic>>? links, Map<String, dynamic>? brand}) => {
      'storefrontProduct': {
        'id': cart,
        'translations': [{'locale': 'en', 'title': 'Product', 'handle': 'product'}],
        'variants': [
          {'id': other, 'title': 'Option', 'sku': 'SKU', 'inStock': true,
            'prices': [{'currencyCode': 'USD', 'amount': '10'}]}
        ],
        if (links != null) 'brands': links,
        if (brand != null) 'primaryBrand': brand,
      }
    };
    Map<String, dynamic> link(String id, {bool primary = true}) =>
        {'brandId': id, 'isPrimary': primary};

    final repository = _repository(MemoryStorefrontStorage(), requests, (request) async {
      switch (request.variables['handle']) {
        case 'two-primaries':
          return payload(links: [link(cart), link(other)],
            brand: {'id': cart, 'name': 'Acme'});
        case 'mismatch':
          return payload(links: [link(cart)], brand: {'id': other, 'name': 'Acme'});
        case 'uppercase-id':
          return payload(links: [link('123E4567-E89B-12D3-A456-426614174000')],
            brand: {'id': '123E4567-E89B-12D3-A456-426614174000', 'name': 'Acme'});
        case 'blank-name':
          return payload(links: [link(cart)], brand: {'id': cart, 'name': '   '});
        case 'no-brand':
          return payload();
        default:
          return payload(links: [link(cart)], brand: {'id': cart, 'name': '  Acme  '});
      }
    });

    final admitted = await repository.product(handle: 'admitted');
    expect(admitted?.brandId, cart);
    expect(admitted?.brandName, 'Acme');
    expect(await repository.product(handle: 'two-primaries'), isNotNull);
    expect((await repository.product(handle: 'two-primaries'))!.brandId, isNull);
    expect((await repository.product(handle: 'mismatch'))!.brandId, isNull);
    expect((await repository.product(handle: 'uppercase-id'))!.brandId, isNull);
    expect((await repository.product(handle: 'blank-name'))!.brandId, isNull);
    expect((await repository.product(handle: 'no-brand'))!.brandId, isNull);
  });

  test('same-brand products filter to active published siblings and cap at eight', () async {
    const current = '123e4567-e89b-12d3-a456-426614174002';
    const sibling = '123e4567-e89b-12d3-a456-426614174003';
    Map<String, dynamic> railItem(String id, {String title = 'Sibling', String status = 'active',
      String publishedAt = '2026-01-01T00:00:00Z'}) => {
        'id': id, 'title': title, 'handle': 'handle-$id', 'vendor': 'Vendor',
        'productType': 'simple', 'tags': <String>[], 'status': status, 'publishedAt': publishedAt,
      };
    final valid = List.generate(10, (index) =>
        railItem('123e4567-e89b-12d3-a456-426614174${100 + index}'));
    final requests = <Request>[];
    final repository = _repository(MemoryStorefrontStorage(), requests, (request) async {
      expect(request.variables['brandId'], cart);
      final filter = request.variables['filter'] as Map<String, dynamic>;
      expect(filter['page'], 1);
      expect(filter['perPage'], 9);
      return {
        'storefrontProductCatalog': {
          'page': 1, 'perPage': 9, 'total': 14, 'hasNext': false,
          'items': [
            ...valid,
            railItem(current),                                   // the current product
            railItem('123e4567-e89b-12d3-a456-426614174200', status: 'archived'),
            railItem('123e4567-e89b-12d3-a456-426614174201', publishedAt: '  '),
            railItem('123e4567-e89b-12d3-a456-426614174202', title: ' '),
            railItem('not-a-uuid'),
            railItem('123e4567-e89b-12d3-a456-426614174203'),
          ],
        }
      };
    });

    final cards = await repository.sameBrandProducts(brandId: cart, excludeProductId: current);
    expect(cards, hasLength(8));
    expect(cards.any((card) => card.id == current), isFalse);
    expect(cards.any((card) => card.id == sibling), isFalse); // not in this payload
    expect(cards.every((card) => card.title == 'Sibling'), isTrue);

    await expectLater(repository.sameBrandProducts(brandId: 'bad', excludeProductId: current),
      throwsFormatException);
    await expectLater(repository.sameBrandProducts(brandId: cart, excludeProductId: 'bad'),
      throwsFormatException);
    expect(requests, hasLength(1));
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
