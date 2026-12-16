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
query StorefrontMobileCatalogPage($locale: String, $filter: StorefrontProductCatalogFilter, $brandId: UUID) {
  storefrontProductCatalog(locale: $locale, filter: $filter, brandId: $brandId) {
    total page perPage hasNext
    items { id title handle vendor productType tags status publishedAt priceFrom { currencyCode amount compareAtAmount onSale } }
  }
}''';

const storefrontMobileBrandsQuery = r'''
query StorefrontMobileBrands($locale: String) {
  brands(filter: { isActive: true }, locale: $locale, perPage: 100) {
    items { id slug name description websiteUrl logoImage { url } }
  }
}''';

const storefrontMobileBrandQuery = r'''
query StorefrontMobileBrand($slug: String!, $locale: String) {
  brandBySlug(slug: $slug, locale: $locale) {
    id slug name description websiteUrl isActive logoImage { url }
  }
}''';

const storefrontMobileCatalogBrandsQuery = r'''
query StorefrontMobileCatalogBrands($locale: String, $search: String) {
  storefrontCatalogBrands(locale: $locale, search: $search) { entries { id name } hasMore }
}''';

const storefrontMobileShopCategoriesQuery = r'''
query MobileStorefrontShopCategories($locale: String!) {
  storefrontCatalogSearchOptions(locale: $locale, shopPreview: true) {
    categoryOptions { value label name parentId imageUrl }
  }
}''';

const storefrontMobileProductQuery = r'''
query StorefrontMobileProduct($locale: String, $id: UUID, $handle: String) {
  storefrontProduct(locale: $locale, id: $id, handle: $handle) {
    id status translations { locale title handle description }
    variants { id title sku inStock prices { currencyCode amount } }
    brands { brandId isPrimary }
    primaryBrand { id name }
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
  Future<StorefrontCatalogPage> catalog({int page = 1, int perPage = 12, String? brandId}) =>
      _readCatalogPage(page: page, perPage: perPage, brandId: brandId, categoryId: null);

  /// The authored category travels inside the catalog filter (web's
  /// `/products?category_id=`); a blank category is the plain read.
  @override
  Future<StorefrontCatalogPage> categoryCatalog({int page = 1, int perPage = 12, String? brandId, String? categoryId}) =>
      _readCatalogPage(page: page, perPage: perPage, brandId: brandId, categoryId: categoryId);

  Future<StorefrontCatalogPage> _readCatalogPage({required int page, required int perPage,
      String? brandId, String? categoryId}) async {
    if (page < 1 || perPage < 1 || perPage > 48) throw const FormatException('Catalog page is invalid');
    if (brandId != null && brandId.trim().isEmpty) throw const FormatException('Brand products are invalid');
    final normalizedCategoryId = categoryId == null || categoryId.trim().isEmpty ? null : categoryId.trim();
    final result = await _client.query(QueryOptions(document: gql(storefrontMobileCatalogPageQuery),
      fetchPolicy: FetchPolicy.networkOnly, variables: <String, dynamic>{'locale': locale,
        'brandId': brandId,
        'filter': <String, dynamic>{'page': page, 'perPage': perPage, 'categoryId': normalizedCategoryId,
          'sortBy': 'published_at', 'sortDirection': 'desc'}}));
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

  /// Web's `fetchShopCategoryOptions`: the shop preview directory; a
  /// failed read throws and is distinct from an empty list.
  @override
  Future<List<ShopCategoryOption>> shopCategoryOptions() async {
    final result = await _client.query(QueryOptions(document: gql(storefrontMobileShopCategoriesQuery),
      fetchPolicy: FetchPolicy.networkOnly, variables: <String, dynamic>{'locale': locale}));
    if (result.hasException) throw result.exception!;
    final payload = result.data?['storefrontCatalogSearchOptions'];
    if (payload is! Map<String, dynamic>) throw const FormatException('Shop categories response is incomplete');
    final options = payload['categoryOptions'];
    if (options is! List || !options.every((option) => option is Map<String, dynamic>)) {
      throw const FormatException('Shop categories are unavailable');
    }
    return List.unmodifiable(options.cast<Map<String, dynamic>>().map(ShopCategoryOption.fromJson));
  }

  @override
  Future<List<StorefrontBrand>> brands() async {
    final result = await _client.query(QueryOptions(document: gql(storefrontMobileBrandsQuery),
      fetchPolicy: FetchPolicy.networkOnly, variables: <String, dynamic>{'locale': locale}));
    if (result.hasException) throw result.exception!;
    final data = result.data;
    if (data == null || !data.containsKey('brands')) {
      throw const FormatException('Brand directory response is incomplete');
    }
    final payload = data['brands'];
    if (payload is! Map<String, dynamic>) throw const FormatException('Brand directory response is invalid');
    final items = payload['items'];
    if (items is! List || !items.every((item) => item is Map<String, dynamic>)) {
      throw const FormatException('Brand directory response is invalid');
    }
    return List.unmodifiable(items.cast<Map<String, dynamic>>().map(_brandFromPayload));
  }

  @override
  Future<StorefrontBrandDetail?> brand(String slug) async {
    if (slug.trim().isEmpty) throw const FormatException('Brand slug is invalid');
    final result = await _client.query(QueryOptions(document: gql(storefrontMobileBrandQuery),
      fetchPolicy: FetchPolicy.networkOnly,
      variables: <String, dynamic>{'slug': slug, 'locale': locale}));
    if (result.hasException) throw result.exception!;
    final data = result.data;
    if (data == null || !data.containsKey('brandBySlug')) {
      // Mirrors web's loadBrand: an unshaped response is a failed read.
      throw const FormatException('Brand could not be loaded');
    }
    final payload = data['brandBySlug'];
    if (payload == null) return null;
    if (payload is! Map<String, dynamic>) throw const FormatException('Brand could not be loaded');
    final isActive = payload['isActive'];
    if (isActive is! bool) throw const FormatException('Brand could not be loaded');
    // Inactive brands read as absence, exactly like web's `brand?.isActive ? brand : null`.
    if (!isActive) return null;
    final brand = _brandFromPayload(payload);
    return StorefrontBrandDetail(id: brand.id, slug: brand.slug, name: brand.name,
      isActive: true, description: brand.description, websiteUrl: brand.websiteUrl, logoUrl: brand.logoUrl);
  }

  @override
  Future<StorefrontBrandDirectory?> brandDirectory({String search = ''}) async {
    final result = await _client.query(QueryOptions(document: gql(storefrontMobileCatalogBrandsQuery),
      fetchPolicy: FetchPolicy.networkOnly,
      variables: <String, dynamic>{'locale': locale, 'search': search.isEmpty ? null : search}));
    if (result.hasException) throw result.exception!;
    final data = result.data;
    if (data == null || !data.containsKey('storefrontCatalogBrands')) {
      throw const FormatException('Brand directory response is incomplete');
    }
    final payload = data['storefrontCatalogBrands'];
    // The owner returns absence for a disabled brand module: the section hides.
    if (payload == null) return null;
    if (payload is! Map<String, dynamic>) throw const FormatException('Brand directory is invalid');
    final entries = payload['entries'];
    final hasMore = payload['hasMore'];
    if (entries is! List || entries.length > 24 || hasMore is! bool) {
      throw const FormatException('Brand directory is invalid');
    }
    // Mirror web's row admission: canonical id, non-empty trimmed name, and
    // a duplicate id cancels the entry (the null-overwrite semantics).
    final rows = <String, StorefrontBrandOption?>{};
    for (final entry in entries) {
      if (entry is! Map<String, dynamic>) continue;
      final id = parseStorefrontBrandId(entry['id'] is String ? entry['id'] as String : null);
      if (id == null) continue;
      final name = entry['name'] is String ? (entry['name'] as String).trim() : '';
      rows[id] = (name.isNotEmpty && !rows.containsKey(id)) ? StorefrontBrandOption(id: id, name: name) : null;
    }
    return StorefrontBrandDirectory(
      entries: List.unmodifiable(rows.values.whereType<StorefrontBrandOption>()),
      hasMore: hasMore,
    );
  }

  StorefrontBrand _brandFromPayload(Map<String, dynamic> payload) {
    final id = payload['id'];
    final slug = payload['slug'];
    final name = payload['name'];
    if (id is! String || id.trim().isEmpty || slug is! String || slug.trim().isEmpty ||
        name is! String || name.trim().isEmpty) {
      throw const FormatException('Brand response is invalid');
    }
    final logoImage = payload['logoImage'];
    final logoUrl = logoImage is Map<String, dynamic> ? logoImage['url'] : null;
    return StorefrontBrand(
      id: id,
      slug: slug,
      name: name,
      description: payload['description'] is String ? payload['description'] as String : null,
      websiteUrl: payload['websiteUrl'] is String ? payload['websiteUrl'] as String : null,
      logoUrl: logoUrl is String && logoUrl.trim().isNotEmpty ? logoUrl : null,
    );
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
    final (brandId, brandName) = _admittedPrimaryBrand(payload);
    return StorefrontProductDetail(id: productId, title: selected == null ? productId : (_nonEmpty(_readString(selected, 'title')) ?? productId),
      description: selected == null ? null : _readOptionalString(selected, 'description'), variants: variantItems,
      brandId: brandId, brandName: brandName);
  }

  /// Mirrors web's `admittedPrimaryBrand`: exactly one primary link, a
  /// canonical non-nil lowercase UUID, an exact id match against the
  /// `primaryBrand` projection and a non-empty trimmed name.
  (String?, String?) _admittedPrimaryBrand(Map<String, dynamic> payload) {
    final links = payload['brands'];
    if (links is! List) return (null, null);
    final primary = links.whereType<Map<String, dynamic>>()
        .where((link) => link['isPrimary'] == true)
        .toList();
    if (primary.length != 1) return (null, null);
    final brandId = primary.first['brandId'];
    final brand = payload['primaryBrand'];
    if (brandId is! String ||
        brandId.length != 36 ||
        brandId == '00000000-0000-0000-0000-000000000000' ||
        !RegExp(r'^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$').hasMatch(brandId) ||
        brand is! Map<String, dynamic> ||
        brand['id'] != brandId ||
        brand['name'] is! String) {
      return (null, null);
    }
    final name = (brand['name'] as String).trim();
    if (name.isEmpty) return (null, null);
    return (brandId, name);
  }

  @override
  Future<List<StorefrontProductSummary>> sameBrandProducts(
      {required String brandId, required String excludeProductId}) async {
    if (parseStorefrontBrandId(brandId) == null) {
      throw const FormatException('Same-brand products are invalid');
    }
    final exclude = parseStorefrontBrandId(excludeProductId);
    if (exclude == null) throw const FormatException('Same-brand products are invalid');
    final result = await _client.query(QueryOptions(document: gql(storefrontMobileCatalogPageQuery),
      fetchPolicy: FetchPolicy.networkOnly, variables: <String, dynamic>{
        'locale': locale, 'brandId': brandId,
        'filter': <String, dynamic>{'page': 1, 'perPage': 9, 'sortBy': 'published_at', 'sortDirection': 'desc'}}));
    if (result.hasException) throw result.exception!;
    final payload = result.data?['storefrontProductCatalog'];
    if (payload is! Map<String, dynamic>) throw const FormatException('Catalog response is incomplete');
    final items = payload['items'];
    if (payload['page'] != 1 || payload['perPage'] != 9 || items is! List ||
        !items.every((item) => item is Map<String, dynamic>)) {
      throw const FormatException('Catalog pagination is invalid');
    }
    final cards = <StorefrontProductSummary>[];
    for (final raw in items.cast<Map<String, dynamic>>()) {
      if (cards.length == 8) break;
      // GraphQL uses GqlProductStatus::Active; archived and unpublished rows
      // never become rail cards even if a projection is malformed.
      final status = raw['status'];
      final publishedAt = raw['publishedAt'];
      final title = raw['title'];
      final handle = raw['handle'];
      if (status is! String || status.toLowerCase() != 'active') continue;
      if (publishedAt is! String || publishedAt.trim().isEmpty) continue;
      if (title is! String || title.trim().isEmpty) continue;
      if (handle is! String) continue;
      final id = parseStorefrontBrandId(raw['id'] is String ? raw['id'] as String : null);
      if (id == null || id == exclude) continue;
      cards.add(_catalogProduct(raw));
    }
    return List.unmodifiable(cards);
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
