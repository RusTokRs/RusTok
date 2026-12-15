import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';
import 'package:rustok_blog_mobile/rustok_blog_mobile.dart';
import 'package:rustok_order_mobile/rustok_order_mobile.dart';
import 'package:rustok_search_mobile/rustok_search_mobile.dart';
import 'package:rustok_frontend_mobile/app_shell/storefront_context.dart';
import 'package:rustok_frontend_mobile/data/storefront_checkout_attempt_store.dart';
import 'package:rustok_frontend_mobile/routes/storefront_router.dart';

import 'support/storefront_memory_storage.dart';

void main() {
  const productId = '123e4567-e89b-12d3-a456-426614174000';
  const otherId = '123e4567-e89b-12d3-a456-426614174001';
  SearchItem product(String id, {String? url}) => SearchItem(id: id, title: 'Product', entityType: 'product', url: url);
  SearchItem article({String? url}) => SearchItem(id: productId, title: 'Article', entityType: 'blog_post', url: url);

  test('canonical commerce and blog search URLs map to mobile routes', () {
    expect(storefrontSearchResultPath(product(productId, url: '/store/products/$productId')),
      '/products/$productId?product_id=$productId');
    expect(storefrontSearchResultPath(product(productId, url: '/en/store/products/$productId')),
      '/products/$productId?product_id=$productId');
    expect(storefrontSearchResultPath(product(productId, url: '/products/creator-kit')),
      '/products/creator-kit?product_id=$productId');
    expect(storefrontSearchResultPath(product('not-an-id', url: '/store/products/$productId')),
      '/products/$productId?product_id=$productId');
    expect(storefrontSearchResultPath(product(productId)), '/products/$productId?product_id=$productId');
    expect(storefrontSearchResultPath(article(url: '/modules/blog?slug=hello%20world')),
      '/blog/hello%20world');
    expect(storefrontSearchResultPath(article(url: '/ru-RU/modules/blog?slug=hello')),
      '/blog/hello');
    expect(storefrontSearchResultPath(article(url: '/en/blog/hello')), '/blog/hello');
    expect(storefrontSearchResultPath(article(url: '/blog/hello?slug=hello')), '/blog/hello');
    expect(storefrontSearchSuggestionPath(SearchSuggestion(text: 'Product', kind: 'document', documentId: productId,
      entityType: 'product', sourceModule: 'commerce', url: '/store/products/$productId')), '/products/$productId?product_id=$productId');
    expect(storefrontSearchSuggestionPath(SearchSuggestion(text: 'Product', kind: 'document', documentId: productId,
      entityType: 'product')), '/products/$productId?product_id=$productId');
    expect(storefrontSearchSuggestionPath(const SearchSuggestion(text: 'phone')), isNull);
    expect(storefrontSearchSuggestionPath(SearchSuggestion(text: 'Wrong owner', kind: 'document', documentId: productId,
      entityType: 'product', sourceModule: 'other', url: '/store/products/$productId')), isNull);
    expect(storefrontSearchQuery(Uri.parse('/search?q=phone')), 'phone');
    expect(storefrontSearchQuery(Uri.parse('/search?q=phone&q=tablet')), isNull);
  });

  test('ambiguous search references and invalid checkout selectors fail closed', () {
    expect(storefrontSearchResultPath(product(productId, url: '/store/products/$otherId')), isNull);
    expect(storefrontSearchResultPath(product(productId, url: '/products/creator-kit?product_id=$otherId')), isNull);
    expect(storefrontSearchResultPath(product(productId, url: '/products/creator-kit?product_id=nope')), isNull);
    expect(storefrontSearchResultPath(product(productId, url: '/products/creator-kit?product_id=$productId&product_id=$productId')), isNull);
    expect(storefrontSearchResultPath(article(url: '/modules/blog?slug=a&slug=b')), isNull);
    expect(storefrontSearchResultPath(article(url: '/blog/hello?slug=other')), isNull);
    expect(storefrontSearchResultPath(article(url: '/blog/hello/extra')), isNull);
    expect(storefrontSearchResultPath(article(url: '/blog/%2F%2Fevil')), isNull);
    expect(storefrontSearchResultPath(article(url: '//example.test/blog/hello')), isNull);
    expect(storefrontSearchResultPath(article(url: 'https://example.test/blog/hello')), isNull);
    expect(storefrontSearchResultPath(article()), isNull);
    expect(storefrontSearchResultPath(product(productId, url: 'javascript:alert(1)')), isNull);
    expect(storefrontBlogPath('..'), isNull);
    expect(storefrontBlogPath('a/b'), isNull);
    expect(storefrontCheckoutCartReference(Uri(path: checkoutPath)), isNull);
    expect(storefrontCheckoutCartReference(Uri(path: checkoutPath, queryParameters: {'cart_id': productId})), productId);
    expect(storefrontCheckoutCartReference(Uri(path: checkoutPath, queryParameters: {'cart_id': 'invalid'})), '');
    expect(storefrontCheckoutCartReference(Uri.parse('$checkoutPath?cart_id=$productId&cart_id=$productId')), '');
  });

  testWidgets('canonical storefront deep links mount mobile product and blog surfaces', (tester) async {
    final router = buildStorefrontRouter(catalogRepository: const _FakeStorefrontCatalogRepository(),
      blogRepository: const _FakeBlogRepository());
    await tester.pumpWidget(ProviderScope(overrides: [storefrontSecureStorageProvider.overrideWithValue(MemoryStorefrontStorage())],
      child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go('/store/products/$productId');
    await tester.pumpAndSettle();
    expect(find.text('Product not found'), findsOneWidget);
    router.go('/en/store/products/$productId?product_id=$otherId');
    await tester.pumpAndSettle();
    expect(find.text('Invalid product identifier'), findsOneWidget);
    router.go('/en/modules/blog?slug=hello');
    await tester.pumpAndSettle();
    expect(find.text('Article not found'), findsOneWidget);
  });

  testWidgets('document suggestions open the mobile product route', (tester) async {
    final search = _SuggestionSearchRepository(productId);
    final router = buildStorefrontRouter(catalogRepository: const _FakeStorefrontCatalogRepository(), searchRepository: search);
    await tester.pumpWidget(ProviderScope(overrides: [storefrontSecureStorageProvider.overrideWithValue(MemoryStorefrontStorage())],
      child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go(searchPath);
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), 'pr');
    await tester.pump(const Duration(milliseconds: 300));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Suggested product'));
    await tester.pumpAndSettle();
    expect(router.routeInformationProvider.value.uri.path, '$productsPath/$productId');
    expect(find.text('Product not found'), findsOneWidget);
    expect(search.queries, isEmpty);
  });

  testWidgets('checkout deep links recover only a cart with local retry proof', (tester) async {
    final checkout = _RecoveryCheckoutRepository();
    final attempts = _RecoveryAttemptStore({productId});
    final router = buildStorefrontRouter(checkoutRepository: checkout);
    await tester.pumpWidget(ProviderScope(overrides: [
      storefrontSecureStorageProvider.overrideWithValue(MemoryStorefrontStorage()),
      storefrontCheckoutAttemptStoreProvider.overrideWithValue(attempts),
    ], child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go('$checkoutPath?cart_id=$productId');
    await tester.pumpAndSettle();
    expect(checkout.reads, [productId]);
    expect(find.text('Recover checkout'), findsOneWidget);
    router.go('$checkoutPath?cart_id=$otherId');
    await tester.pumpAndSettle();
    expect(find.text('The checkout cart does not match the current cart.'), findsOneWidget);
    expect(checkout.reads, [productId]);
  });

  testWidgets('secure proof survives a restart and a confirmed deep link cannot be reused', (tester) async {
    tester.view.physicalSize = const Size(800, 1600);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    final storage = MemoryStorefrontStorage();
    const input = CheckoutInput(cartId: productId, fullName: 'Test Customer', email: 'customer@example.com',
      phone: '123456', countryCode: 'US', city: 'City', street: 'Street', postalCode: '', notes: '', selections: []);
    final namespace = 'rustok.mobile.storefront.checkout-attempt:${Uri.encodeComponent('default')}';
    final beforeRestart = SecureStorefrontCheckoutAttemptStore(storage: storage, namespace: namespace);
    final key = await beforeRestart.keyFor(productId, checkoutInputFingerprint(input, 'en'));
    final checkout = _RecoveryCheckoutRepository();
    final router = buildStorefrontRouter(checkoutRepository: checkout, orderRepository: const _GuestOrderRepository());
    await tester.pumpWidget(ProviderScope(overrides: [storefrontSecureStorageProvider.overrideWithValue(storage)],
      child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go('$checkoutPath?cart_id=${productId.toUpperCase()}');
    await tester.pumpAndSettle();
    expect(checkout.reads, [productId.toUpperCase()]);
    expect(find.text('Recover checkout'), findsOneWidget);
    await tester.tap(find.text('Recover checkout'));
    await tester.pumpAndSettle();
    for (final field in {'Full name': 'Test Customer', 'Email': 'customer@example.com', 'Phone': '123456',
      'City': 'City', 'Street address': 'Street'}) {
      final finder = find.widgetWithText(TextFormField, field.key);
      await tester.ensureVisible(finder);
      await tester.enterText(finder, field.value);
    }
    await tester.ensureVisible(find.text('Retry checkout'));
    await tester.tap(find.text('Retry checkout'));
    await tester.pumpAndSettle();
    expect(find.text('Order confirmed'), findsOneWidget);
    expect(checkout.keys, [key]);
    expect(checkout.inputs.single.metadata, input.metadata);
    final afterRestart = SecureStorefrontCheckoutAttemptStore(storage: storage, namespace: namespace);
    expect(await afterRestart.contains(productId), isFalse);
    await tester.tap(find.text('View order'));
    await tester.pumpAndSettle();
    expect(router.routeInformationProvider.value.uri.path, '$ordersPath/order');
    expect(find.text('Sign in to view this order.'), findsOneWidget);
    router.go(homePath);
    await tester.pumpAndSettle();
    router.go('$checkoutPath?cart_id=${productId.toUpperCase()}');
    await tester.pumpAndSettle();
    expect(find.text('The checkout cart does not match the current cart.'), findsOneWidget);
    expect(checkout.reads, [productId.toUpperCase()]);
  });

  testWidgets('checkout waits for the persisted cart before evaluating a deep link', (tester) async {
    final checkout = _RecoveryCheckoutRepository();
    final attempts = _RecoveryAttemptStore({otherId});
    final storage = MemoryStorefrontStorage();
    final gate = Completer<void>();
    storage.gates[storefrontCartStorageKey('default')] = gate;
    storage.values[storefrontCartStorageKey('default')] = jsonEncode({'cartId': productId});
    final router = buildStorefrontRouter(checkoutRepository: checkout);
    await tester.pumpWidget(ProviderScope(overrides: [storefrontSecureStorageProvider.overrideWithValue(storage),
      storefrontCheckoutAttemptStoreProvider.overrideWithValue(attempts)], child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go('$checkoutPath?cart_id=$otherId');
    await tester.pump();
    await tester.pump();
    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    expect(checkout.reads, isEmpty);
    gate.complete();
    await tester.pumpAndSettle();
    expect(find.text('The checkout cart does not match the current cart.'), findsOneWidget);
    expect(checkout.reads, isEmpty);
  });

  testWidgets('checkout cart storage errors can be retried without treating them as no cart', (tester) async {
    final checkout = _RecoveryCheckoutRepository();
    final attempts = _RecoveryAttemptStore({productId});
    final storage = MemoryStorefrontStorage()..failRead = true;
    final router = buildStorefrontRouter(checkoutRepository: checkout);
    await tester.pumpWidget(ProviderScope(overrides: [storefrontSecureStorageProvider.overrideWithValue(storage),
      storefrontCheckoutAttemptStoreProvider.overrideWithValue(attempts)], child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go('$checkoutPath?cart_id=$productId');
    await tester.pumpAndSettle();
    expect(find.text('Cart storage is unavailable'), findsOneWidget);
    expect(checkout.reads, isEmpty);
    storage.failRead = false;
    storage.values[storefrontCartStorageKey('default')] = jsonEncode({'cartId': productId});
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(checkout.reads, [productId]);
    expect(find.text('Recover checkout'), findsOneWidget);
  });

  testWidgets('renders storefront home with host-owned runtime context', (
    tester,
  ) async {
    final router = buildStorefrontRouter();

    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontSecureStorageProvider.overrideWithValue(MemoryStorefrontStorage()),
          storefrontRuntimeContextProvider.overrideWithValue(
            const StorefrontRuntimeContext(
              serverBaseUrl: 'https://example.test',
              tenantSlug: 'acme',
              locale: 'ru',
            ),
          ),
        ],
        child: MaterialApp.router(routerConfig: router),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('RusTok Storefront'), findsOneWidget);
    expect(find.text('Mobile storefront host'), findsOneWidget);
    expect(find.textContaining('tenant: acme · locale: ru'), findsOneWidget);
    expect(find.text('Storefront modules'), findsOneWidget);
    expect(find.text('/products'), findsOneWidget);
    expect(find.text('/search'), findsOneWidget);
  });

  testWidgets('navigates to catalog and module placeholder routes', (
    tester,
  ) async {
    const catalogRepo = _FakeStorefrontCatalogRepository();
    final router = buildStorefrontRouter(catalogRepository: catalogRepo, blogRepository: const _FakeBlogRepository());

    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontSecureStorageProvider.overrideWithValue(MemoryStorefrontStorage()),
          storefrontCatalogRepositoryProvider.overrideWithValue(catalogRepo),
        ],
        child: MaterialApp.router(routerConfig: router),
      ),
    );
    await tester.pumpAndSettle();

    await tester.tap(find.text('Catalog').last);
    await tester.pumpAndSettle();
    expect(
      find.text('Module-owned mobile surface mounted by the storefront host.'),
      findsOneWidget,
    );
    expect(find.text('Creator kit'), findsOneWidget);

    await tester.tap(find.text('Cart').last);
    await tester.pumpAndSettle();
    expect(
      find.text('Customer checkout preview without admin affordances.'),
      findsOneWidget,
    );
    expect(find.text('Order summary'), findsOneWidget);

    router.go(checkoutPath);
    await tester.pumpAndSettle();
    expect(find.text('Checkout'), findsWidgets);
    expect(find.text('Start a cart before checkout.'), findsOneWidget);

    router.go(homePath);
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.text('/blog'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('/blog'));
    await tester.pumpAndSettle();
    expect(find.text('Blog'), findsOneWidget);
    expect(find.text('No published articles yet.'), findsOneWidget);

    router.go('$storefrontModulesRootPath/products');
    await tester.pumpAndSettle();
    expect(find.text('Creator kit'), findsOneWidget);
    expect(
      find.text('Module-owned mobile surface mounted by the storefront host.'),
      findsOneWidget,
    );

    router.go('$storefrontModulesRootPath/cart');
    await tester.pumpAndSettle();
    expect(
      find.text('Customer checkout preview without admin affordances.'),
      findsOneWidget,
    );
  });
}

class _FakeStorefrontCatalogRepository extends StorefrontCatalogRepository {
  const _FakeStorefrontCatalogRepository();

  @override
  Future<StorefrontProductDetail?> product({String? id, String? handle}) async => null;

  @override
  Future<List<StorefrontProductSummary>> featuredProducts() async {
    return const [
      StorefrontProductSummary(
        id: 'creator-kit',
        title: 'Creator kit',
        description: 'Mounted through the storefront shell.',
        priceLabel: '49.00 USD',
        variantId: 'creator-kit-variant',
      ),
    ];
  }

  @override
  Future<List<StorefrontCartLine>> cartLines() async {
    return const [
      StorefrontCartLine(
        lineId: 'line-starter-hoodie',
        productId: 'creator-kit',
        title: 'Creator kit',
        quantity: 1,
        priceLabel: '49.00 USD',
      ),
    ];
  }

  @override
  Future<StorefrontCartWriteResult> createCart(
    StorefrontCreateCartDraft draft,
  ) async {
    return const StorefrontCartWriteResult(
      cartId: 'cart-1',
      lines: <StorefrontCartLine>[],
    );
  }

  @override
  Future<StorefrontCartWriteResult> addCartLine(
    StorefrontAddCartLineDraft draft,
  ) async {
    return StorefrontCartWriteResult(
      cartId: 'cart-1',
      lines: await cartLines(),
    );
  }

  @override
  Future<StorefrontCartWriteResult> updateCartLine(
    StorefrontUpdateCartLineDraft draft,
  ) async {
    return StorefrontCartWriteResult(
      cartId: 'cart-1',
      lines: await cartLines(),
    );
  }

  @override
  Future<StorefrontCartWriteResult> removeCartLine(String lineId) async {
    return const StorefrontCartWriteResult(
      cartId: 'cart-1',
      lines: <StorefrontCartLine>[],
    );
  }
}

class _FakeBlogRepository implements BlogRepository {
  const _FakeBlogRepository();
  @override
  Future<BlogPostPage> list({String? after, String? tag, String? categoryId}) async => const BlogPostPage(items: []);
  @override
  Future<BlogPostDetail?> post(String slug, {int commentsPage = 1}) async => null;
}

class _GuestOrderRepository implements OrderRepository {
  const _GuestOrderRepository();
  @override
  Future<OrderPage> storefrontOrders({int page = 1, String? status}) async =>
    throw const OrderAccessException(OrderAccess.unauthenticated);
  @override
  Future<OrderSummary?> storefrontOrder(String id) async =>
    throw const OrderAccessException(OrderAccess.unauthenticated);
  @override
  Future<OrderPage> adminOrders({int page = 1, String? status}) async => throw UnsupportedError('storefront only');
  @override
  Future<OrderSummary?> adminOrder(String id) async => throw UnsupportedError('storefront only');
}

class _SuggestionSearchRepository implements SearchRepository {
  _SuggestionSearchRepository(this.id);
  final String id;
  final queries = <String>[];
  @override
  Future<SearchPage> search(String query, {String? presetKey, int offset = 0}) async {
    queries.add(query);
    return const SearchPage(items: [], total: 0);
  }
  @override
  Future<List<SearchSuggestion>> suggestions(String query) async => [SearchSuggestion(text: 'Suggested product',
    kind: 'document', documentId: id, entityType: 'product', sourceModule: 'commerce', url: '/store/products/$id')];
  @override
  Future<List<SearchPreset>> presets() async => [];
}

class _RecoveryAttemptStore implements CheckoutAttemptStore, CheckoutAttemptRecovery {
  _RecoveryAttemptStore(this.saved);
  final Set<String> saved;
  @override
  Future<bool> contains(String cartId) async => saved.contains(cartId.toLowerCase());
  @override
  Future<String?> existing(String cartId, String fingerprint) async => saved.contains(cartId.toLowerCase()) ? 'proof' : null;
  @override
  Future<String> keyFor(String cartId, String fingerprint) async => 'proof';
  @override
  Future<void> clear(String cartId) async { saved.remove(cartId.toLowerCase()); }
}

class _RecoveryCheckoutRepository implements StorefrontCheckoutRepository {
  final reads = <String>[];
  final keys = <String>[];
  final inputs = <CheckoutInput>[];
  @override
  Future<CheckoutCart?> cart(String id) async {
    reads.add(id);
    return CheckoutCart(id: id, status: 'completed', currency: 'USD', total: '10', lineCount: 1, groups: const []);
  }
  @override
  Future<CheckoutCart> selectShipping(String cartId, List<CheckoutShippingSelection> selections) async => (await cart(cartId))!;
  @override
  Future<CheckoutResult> complete(String idempotencyKey, CheckoutInput input) async {
    keys.add(idempotencyKey); inputs.add(input);
    return const CheckoutResult(orderId: 'order', orderStatus: 'pending');
  }
}
