import 'dart:convert';

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:graphql/client.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';

import '../app_shell/storefront_context.dart';

const storefrontMobileCatalogQuery = r'''
  query StorefrontMobileCatalog($input: SearchPreviewInput!) {
    storefrontSearch(input: $input) {
      items {
        id
        entityType
        title
        snippet
        url
        payload
      }
    }
  }
''';

const storefrontMobileCatalogPageQuery = r'''
query StorefrontMobileCatalogPage($locale: String, $filter: StorefrontProductCatalogFilter) {
  storefrontProductCatalog(locale: $locale, filter: $filter) {
    total page perPage hasNext
    items { id title handle vendor productType tags priceFrom { currencyCode amount compareAtAmount onSale } }
  }
}''';

const storefrontMobileProductQuery = r'''
query StorefrontMobileProduct($locale: String, $id: UUID, $handle: String) {
  storefrontProduct(locale: $locale, id: $id, handle: $handle) {
    id status translations { locale title handle description }
    variants { id title sku inStock prices { currencyCode amount } }
  }
}''';

const storefrontMobileCartQuery = r'''
  query StorefrontMobileCart($id: UUID!) {
    storefrontCart(id: $id) {
      id
      lineItems {
        id
        productId
        variantId
        title
        quantity
        totalPrice
        currencyCode
      }
    }
  }
''';

const storefrontMobileCreateCartMutation = r'''
  mutation StorefrontMobileCreateCart($input: CreateStorefrontCartInput!) {
    createStorefrontCart(input: $input) {
      cart {
        id
        lineItems {
          id
          productId
          variantId
          title
          quantity
          totalPrice
          currencyCode
        }
      }
    }
  }
''';

const storefrontMobileAddCartLineMutation = r'''
  mutation StorefrontMobileAddCartLine(
    $cartId: UUID!
    $input: AddStorefrontCartLineItemInput!
  ) {
    addStorefrontCartLineItem(cartId: $cartId, input: $input) {
      id
      lineItems {
        id
        productId
        variantId
        title
        quantity
        totalPrice
        currencyCode
      }
    }
  }
''';

const storefrontMobileUpdateCartLineMutation = r'''
  mutation StorefrontMobileUpdateCartLine(
    $cartId: UUID!
    $lineId: UUID!
    $input: UpdateStorefrontCartLineItemInput!
  ) {
    updateStorefrontCartLineItem(
      cartId: $cartId
      lineId: $lineId
      input: $input
    ) {
      id
      lineItems {
        id
        productId
        variantId
        title
        quantity
        totalPrice
        currencyCode
      }
    }
  }
''';

const storefrontMobileRemoveCartLineMutation = r'''
  mutation StorefrontMobileRemoveCartLine($cartId: UUID!, $lineId: UUID!) {
    removeStorefrontCartLineItem(cartId: $cartId, lineId: $lineId) {
      id
      lineItems {
        id
        productId
        variantId
        title
        quantity
        totalPrice
        currencyCode
      }
    }
  }
''';

final hostStorefrontCatalogRepositoryProvider =
    Provider<StorefrontCatalogRepository>((ref) {
  final client = ref.watch(storefrontGraphQlClientProvider);
  final runtime = ref.watch(storefrontRuntimeContextProvider);
  final cartIdStore = ref.watch(storefrontCartIdStoreProvider);
  return GraphQlStorefrontCatalogRepository(
    client: client,
    locale: runtime.locale,
    cartIdStore: cartIdStore,
  );
});

class GraphQlStorefrontCatalogRepository extends StorefrontCatalogRepository {
  GraphQlStorefrontCatalogRepository({
    required GraphQLClient client,
    required this.locale,
    required StorefrontCartIdStore cartIdStore,
  })  : _client = client,
        _cartIdStore = cartIdStore;

  final GraphQLClient _client;
  final String locale;
  final StorefrontCartIdStore _cartIdStore;
  Future<StorefrontCartWriteResult>? _cartCreation;

  /// Synchronous cache only; repository operations await hydration themselves.
  String? get cartId => _cartIdStore.read();
  Future<String?> _readyCartId() async {
    await _cartIdStore.ready();
    return _cartIdStore.read();
  }

  @override
  Future<List<StorefrontProductSummary>> featuredProducts() async {
    final result = await _client.query(
      QueryOptions(
        document: gql(storefrontMobileCatalogQuery),
        fetchPolicy: FetchPolicy.networkOnly,
        variables: <String, dynamic>{
          'input': <String, dynamic>{
            'query': '',
            'locale': locale,
            'limit': 12,
            'entityTypes': <String>['product'],
          },
        },
      ),
    );

    if (result.hasException) {
      throw result.exception!;
    }

    final payload = result.data?['storefrontSearch'];
    if (payload is! Map<String, dynamic>) throw const FormatException('Catalog response is incomplete');

    final items = payload['items'];
    if (items is! List || !items.every((item) => item is Map<String, dynamic>)) {
      throw const FormatException('Catalog items are invalid');
    }

    return List.unmodifiable(
      items
          .whereType<Map<String, dynamic>>()
          .where((item) => item['entityType'] == 'product')
          .map(_productFromSearchItem),
    );
  }

  @override
  Future<StorefrontCatalogPage> catalog({int page = 1, int perPage = 12}) async {
    if (page < 1 || perPage < 1 || perPage > 48) throw const FormatException('Catalog page is invalid');
    final result = await _client.query(QueryOptions(document: gql(storefrontMobileCatalogPageQuery),
      fetchPolicy: FetchPolicy.networkOnly, variables: <String, dynamic>{'locale': locale,
        'filter': <String, dynamic>{'page': page, 'perPage': perPage, 'sortBy': 'published_at', 'sortDirection': 'desc'}}));
    if (result.hasException) throw result.exception!;
    final payload = result.data?['storefrontProductCatalog'];
    if (payload is! Map<String, dynamic>) throw const FormatException('Catalog response is incomplete');
    final receivedPage = payload['page'];
    final receivedPerPage = payload['perPage'];
    final total = payload['total'];
    final hasNext = payload['hasNext'];
    final items = payload['items'];
    if (receivedPage is! int || receivedPage != page || receivedPerPage is! int || receivedPerPage != perPage ||
        total is! int || total < 0 || hasNext is! bool || items is! List ||
        !items.every((item) => item is Map<String, dynamic>)) throw const FormatException('Catalog pagination is invalid');
    if (items.length > perPage || (total == 0 && (items.isNotEmpty || hasNext)) || (hasNext && items.isEmpty)) {
      throw const FormatException('Catalog pagination is inconsistent');
    }
    return StorefrontCatalogPage(items: List.unmodifiable(items.cast<Map<String, dynamic>>().map(_catalogProduct)),
      page: receivedPage, perPage: receivedPerPage, total: total, hasNext: hasNext);
  }

  @override
  Future<StorefrontProductDetail?> product({String? id, String? handle}) async {
    final subject = _nonEmpty(id) ?? _nonEmpty(handle);
    if (subject == null) return null;
    final result = await _client.query(QueryOptions(document: gql(storefrontMobileProductQuery),
      fetchPolicy: FetchPolicy.networkOnly, variables: <String, dynamic>{'locale': locale,
        if (_nonEmpty(id) != null) 'id': _nonEmpty(id) else 'handle': _nonEmpty(handle)}));
    if (result.hasException) throw result.exception!;
    if (result.data == null || !result.data!.containsKey('storefrontProduct')) throw const FormatException('Product response is unavailable');
    if (result.data!['storefrontProduct'] == null) return null;
    final payload = result.data!['storefrontProduct'];
    if (payload is! Map<String, dynamic>) throw const FormatException('Product response is invalid');
    final productId = _readString(payload, 'id');
    if (productId.isEmpty || (_nonEmpty(id) != null && productId.toLowerCase() != _nonEmpty(id)!.toLowerCase())) throw const FormatException('Product response does not match the selector');
    final translations = payload['translations'];
    final variants = payload['variants'];
    if (translations is! List || variants is! List ||
        !translations.every((item) => item is Map<String, dynamic>) ||
        !variants.every((item) => item is Map<String, dynamic>)) throw const FormatException('Product data is incomplete');
    final translated = translations.whereType<Map<String, dynamic>>().toList();
    Map<String, dynamic>? selected;
    for (final item in translated) { if (item['locale'] == locale) { selected = item; break; } }
    selected ??= translated.isEmpty ? null : translated.first;
    final variantItems = <StorefrontProductVariant>[];
    for (final item in variants.cast<Map<String, dynamic>>()) {
      final variantId = _readString(item, 'id');
      if (variantId.isEmpty || item['inStock'] is! bool) throw const FormatException('Product variant data is incomplete');
      variantItems.add(StorefrontProductVariant(id: variantId, title: _readString(item, 'title'),
        sku: _readOptionalString(item, 'sku'), inStock: item['inStock'] == true, priceLabel: _variantPriceLabel(item)));
    }
    return StorefrontProductDetail(id: productId, title: selected == null ? productId : (_nonEmpty(_readString(selected, 'title')) ?? productId),
      description: selected == null ? null : _readOptionalString(selected, 'description'), variants: variantItems);
  }

  @override
  Future<List<StorefrontCartLine>> cartLines() async {
    final id = (await _readyCartId())?.trim();
    if (id == null || id.isEmpty) {
      return const <StorefrontCartLine>[];
    }

    final payload = await _cartPayload(id);
    final currentId = (await _readyCartId())?.trim();
    if (currentId?.toLowerCase() != id.toLowerCase()) return cartLines();
    if (payload == null) {
      await _cartIdStore.clearIfMatches(id);
      return const <StorefrontCartLine>[];
    }
    return _cartLinesFromPayload(payload);
  }

  Future<Map<String, dynamic>?> _cartPayload(String id) async {
    final result = await _client.query(QueryOptions(document: gql(storefrontMobileCartQuery),
      fetchPolicy: FetchPolicy.networkOnly, variables: <String, dynamic>{'id': id}));
    if (result.hasException) throw result.exception!;
    if (result.data == null || !result.data!.containsKey('storefrontCart')) {
      throw const FormatException('Cart response is incomplete');
    }
    final payload = result.data!['storefrontCart'];
    if (payload == null) return null;
    if (payload is! Map<String, dynamic>) throw const FormatException('Cart response is incomplete');
    if (_readString(payload, 'id').toLowerCase() != id.toLowerCase()) throw const FormatException('Cart reference mismatch');
    return payload;
  }

  @override
  Future<StorefrontCartWriteResult> createCart(StorefrontCreateCartDraft draft) async {
    final pending = _cartCreation;
    if (pending != null) return pending;
    final future = _createCart(draft);
    _cartCreation = future;
    try { return await future; } finally { if (identical(_cartCreation, future)) _cartCreation = null; }
  }

  Future<StorefrontCartWriteResult> _createCart(StorefrontCreateCartDraft draft) async {
    final existing = (await _readyCartId())?.trim();
    if (existing != null && existing.isNotEmpty) {
      final payload = await _cartPayload(existing);
      final current = (await _readyCartId())?.trim();
      if (current != null && current.isNotEmpty && current.toLowerCase() != existing.toLowerCase()) return _createCart(draft);
      if (payload != null && current?.toLowerCase() == existing.toLowerCase()) return _rememberCart(payload);
      if (payload == null && current?.toLowerCase() == existing.toLowerCase()) await _cartIdStore.clearIfMatches(existing);
      final replacement = (await _readyCartId())?.trim();
      if (replacement != null && replacement.isNotEmpty && replacement.toLowerCase() != existing.toLowerCase()) return _createCart(draft);
    }
    final input = <String, dynamic>{
      if (_nonEmpty(draft.email) != null) 'email': _nonEmpty(draft.email),
      if (_nonEmpty(draft.currencyCode) != null)
        'currencyCode': _nonEmpty(draft.currencyCode),
      if (_nonEmpty(draft.countryCode) != null)
        'countryCode': _nonEmpty(draft.countryCode),
      'locale': _nonEmpty(draft.locale) ?? locale,
      'metadata': '{"source":"rustok-flutter-storefront"}',
    };
    final result = await _client.mutate(
      MutationOptions(
        document: gql(storefrontMobileCreateCartMutation),
        fetchPolicy: FetchPolicy.noCache,
        variables: <String, dynamic>{'input': input},
      ),
    );

    if (result.hasException) {
      throw result.exception!;
    }

    final payload = _readCartPayload(result.data, 'createStorefrontCart');
    final createdId = _readString(payload, 'id');
    if (createdId.isEmpty) throw const FormatException('Cart mutation was not confirmed');
    final replacement = (await _readyCartId())?.trim();
    if (replacement != null && replacement.isNotEmpty && replacement.toLowerCase() != createdId.toLowerCase()) return _createCart(draft);
    return _rememberCart(payload);
  }

  @override
  Future<StorefrontCartWriteResult> addCartLine(
    StorefrontAddCartLineDraft draft,
  ) async {
    final id = await _ensureCartId();
    final result = await _client.mutate(
      MutationOptions(
        document: gql(storefrontMobileAddCartLineMutation),
        fetchPolicy: FetchPolicy.noCache,
        variables: <String, dynamic>{
          'cartId': id,
          'input': <String, dynamic>{
            'variantId': draft.variantId,
            'quantity': draft.quantity,
            'metadata': '{"source":"rustok-flutter-storefront"}',
          },
        },
      ),
    );

    if (result.hasException) {
      throw result.exception!;
    }

    final payload = _readCartPayload(result.data, 'addStorefrontCartLineItem');
    if (_readString(payload, 'id').toLowerCase() != id.toLowerCase()) throw const FormatException('Cart reference mismatch');
    return _rememberCart(payload);
  }

  @override
  Future<StorefrontCartWriteResult> updateCartLine(
    StorefrontUpdateCartLineDraft draft,
  ) async {
    final id = await _requireCartId();
    final result = await _client.mutate(
      MutationOptions(
        document: gql(storefrontMobileUpdateCartLineMutation),
        fetchPolicy: FetchPolicy.noCache,
        variables: <String, dynamic>{
          'cartId': id,
          'lineId': draft.lineId,
          'input': <String, dynamic>{'quantity': draft.quantity},
        },
      ),
    );

    if (result.hasException) {
      throw result.exception!;
    }

    final payload = _readCartPayload(
      result.data,
      'updateStorefrontCartLineItem',
    );
    if (_readString(payload, 'id').toLowerCase() != id.toLowerCase()) throw const FormatException('Cart reference mismatch');
    return _rememberCart(payload);
  }

  @override
  Future<StorefrontCartWriteResult> removeCartLine(String lineId) async {
    final id = await _requireCartId();
    final result = await _client.mutate(
      MutationOptions(
        document: gql(storefrontMobileRemoveCartLineMutation),
        fetchPolicy: FetchPolicy.noCache,
        variables: <String, dynamic>{'cartId': id, 'lineId': lineId},
      ),
    );

    if (result.hasException) {
      throw result.exception!;
    }

    final payload = _readCartPayload(
      result.data,
      'removeStorefrontCartLineItem',
    );
    if (_readString(payload, 'id').toLowerCase() != id.toLowerCase()) throw const FormatException('Cart reference mismatch');
    return _rememberCart(payload);
  }

  Future<StorefrontCartWriteResult> _rememberCart(Map<String, dynamic> payload) async {
    final id = _readString(payload, 'id');
    if (id.isEmpty) throw const FormatException('Cart mutation was not confirmed');
    final current = (await _readyCartId())?.trim();
    if (current != null && current.isNotEmpty && current.toLowerCase() != id.toLowerCase()) {
      throw StateError('The current storefront cart changed');
    }
    if (current == null || current.isEmpty) await _cartIdStore.write(id);
    return StorefrontCartWriteResult(
      cartId: id,
      lines: _cartLinesFromPayload(payload),
    );
  }

  Future<String> _ensureCartId() async {
    final id = (await _readyCartId())?.trim();
    if (id != null && id.isNotEmpty) return id;
    return (await createCart(StorefrontCreateCartDraft(locale: locale))).cartId;
  }

  Future<String> _requireCartId() async {
    final id = (await _readyCartId())?.trim();
    if (id == null || id.isEmpty) {
      throw StateError('Create a storefront cart before changing cart lines.');
    }
    return id;
  }
}

Map<String, dynamic> _readCartPayload(
  Map<String, dynamic>? data,
  String rootKey,
) {
  final payload = data?[rootKey];
  if (payload is! Map<String, dynamic>) throw const FormatException('Cart mutation response is incomplete');
  final nestedCart = payload['cart'];
  if (nestedCart is Map<String, dynamic>) {
    return nestedCart;
  }
  return payload;
}

List<StorefrontCartLine> _cartLinesFromPayload(Map<String, dynamic> payload) {
  final items = payload['lineItems'];
  if (items is! List || !items.every((item) => item is Map<String, dynamic>)) {
    throw const FormatException('Cart line response is incomplete');
  }

  return List.unmodifiable(
    items.whereType<Map<String, dynamic>>().map(_cartLineFromJson),
  );
}

StorefrontCartLine _cartLineFromJson(Map<String, dynamic> item) {
  final lineId = _readString(item, 'id');
  final productId = _readOptionalString(item, 'productId') ??
      _readOptionalString(item, 'product_id') ??
      _readOptionalString(item, 'variantId') ??
      _readOptionalString(item, 'variant_id') ??
      _readString(item, 'title');
  final quantity = item['quantity'];
  return StorefrontCartLine(
    lineId: lineId,
    productId: productId,
    title: _readString(item, 'title'),
    quantity: quantity is int ? quantity : 0,
    priceLabel: _cartLinePriceLabel(item),
  );
}

String _cartLinePriceLabel(Map<String, dynamic> item) {
  final total = _readOptionalString(item, 'totalPrice') ??
      _readOptionalString(item, 'total_price');
  final currency = _readOptionalString(item, 'currencyCode') ??
      _readOptionalString(item, 'currency_code');
  if (total == null) {
    return currency ?? '';
  }
  if (currency == null) {
    return total;
  }
  return '$total $currency';
}

StorefrontProductSummary _catalogProduct(Map<String, dynamic> item) {
  final id = _nonEmpty(_readString(item, 'id'));
  final title = item['title'];
  final handle = item['handle'];
  final tags = item['tags'];
  final price = item['priceFrom'];
  if (id == null || title is! String || (handle != null && handle is! String) ||
      (tags != null && (tags is! List || !tags.every((tag) => tag is String))) ||
      (price != null && price is! Map<String, dynamic>)) throw const FormatException('Catalog product is incomplete');
  String? priceLabel;
  if (price is Map<String, dynamic>) {
    final amount = _nonEmpty(_readString(price, 'amount'));
    final currency = _nonEmpty(_readString(price, 'currencyCode'));
    if (amount == null || currency == null || (price['onSale'] != null && price['onSale'] is! bool)) {
      throw const FormatException('Catalog price is incomplete');
    }
    priceLabel = 'From $amount $currency';
  }
  final isBundle = _readOptionalString(item, 'productType')?.toLowerCase() == 'bundle' ||
    (tags is List && tags.whereType<String>().any((tag) => tag.toLowerCase() == 'bundle'));
  return StorefrontProductSummary(id: id, title: _nonEmpty(title) ?? id,
    handle: _nonEmpty(handle as String?), description: _readOptionalString(item, 'vendor') ?? 'Published storefront product',
    priceLabel: priceLabel ?? 'Open product details',
    badge: price is Map<String, dynamic> && price['onSale'] == true ? 'Sale' : isBundle ? 'Bundle' : null);
}

StorefrontProductSummary _productFromSearchItem(Map<String, dynamic> item) {
  final details = _decodePayload(item['payload']);
  final id = _readString(item, 'id');
  final title = _readString(item, 'title');
  final snippet = _readOptionalString(item, 'snippet');
  final url = _readOptionalString(item, 'url');
  final uri = url == null ? null : Uri.tryParse(url);
  final handle = _readOptionalString(details, 'handle') ?? (uri != null && uri.pathSegments.length >= 2 && uri.pathSegments.contains('products')
    ? uri.pathSegments.last : null);

  return StorefrontProductSummary(
    id: id,
    handle: handle,
    title: title.isNotEmpty ? title : id,
    description: snippet ?? url ?? 'Published storefront product',
    priceLabel: _priceLabel(details),
    variantId: _readOptionalString(details, 'variantId') ??
        _readOptionalString(details, 'variant_id'),
    badge: _readOptionalString(details, 'badge'),
  );
}

Map<String, dynamic> _decodePayload(Object? value) {
  if (value is! String || value.trim().isEmpty) {
    return const <String, dynamic>{};
  }

  try {
    final decoded = jsonDecode(value);
    if (decoded is Map<String, dynamic>) {
      return decoded;
    }
  } on FormatException {
    return const <String, dynamic>{};
  }
  return const <String, dynamic>{};
}

String _variantPriceLabel(Map<String, dynamic> variant) {
  final prices = variant['prices'];
  if (prices is! List) return 'Price unavailable';
  for (final item in prices.whereType<Map<String, dynamic>>()) {
    final amount = _readOptionalString(item, 'amount');
    if (amount == null) continue;
    final currency = _readOptionalString(item, 'currencyCode');
    return currency == null ? amount : '$amount $currency';
  }
  return 'Price unavailable';
}

String _priceLabel(Map<String, dynamic> payload) {
  final price = _readOptionalString(payload, 'price') ??
      _readOptionalString(payload, 'priceLabel') ??
      _readOptionalString(payload, 'price_label');
  return price ?? 'Open product details';
}

String? _nonEmpty(String? value) {
  final trimmed = value?.trim();
  return trimmed == null || trimmed.isEmpty ? null : trimmed;
}

String _readString(Map<String, dynamic> json, String key) {
  final value = json[key];
  return value is String ? value : '';
}

String? _readOptionalString(Map<String, dynamic> json, String key) {
  final value = json[key];
  return value is String && value.isNotEmpty ? value : null;
}
