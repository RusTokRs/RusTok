import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';
import 'package:rustok_blog_mobile/rustok_blog_mobile.dart';
import 'package:rustok_forum_mobile/rustok_forum_mobile.dart';
import 'package:rustok_notifications_mobile/rustok_notifications_mobile.dart';
import 'package:rustok_order_mobile/rustok_order_mobile.dart';
import 'package:rustok_pricing_mobile/rustok_pricing_mobile.dart';
import 'package:rustok_profiles_mobile/rustok_profiles_mobile.dart';
import 'package:rustok_search_mobile/rustok_search_mobile.dart';
import 'package:rustok_frontend_mobile/app_shell/storefront_context.dart';
import 'package:rustok_frontend_mobile/data/storefront_checkout_attempt_store.dart';
import 'package:rustok_pages_mobile/rustok_pages_mobile.dart';
import 'package:rustok_frontend_mobile/routes/storefront_router.dart';

import 'support/fake_pages_repository.dart';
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

  test('owner notification routes map only onto mounted mobile surfaces', () {
    expect(storefrontNotificationRoutePath('/modules/blog?slug=hello'), '/blog/hello');
    expect(storefrontNotificationRoutePath('/en/blog/hello'), '/blog/hello');
    expect(storefrontNotificationRoutePath('/blog'), '/blog');
    expect(storefrontNotificationRoutePath('/orders/$productId'), '/orders/$productId');
    expect(storefrontNotificationRoutePath('/orders'), '/orders');
    expect(storefrontNotificationRoutePath('/products/creator-kit'), '/products/creator-kit');
    expect(storefrontNotificationRoutePath('/products'), '/products');
    expect(storefrontNotificationRoutePath('/modules/orders/$productId'), '/orders/$productId');
    // The mounted forum surface resolves owner producers onto its routes.
    expect(storefrontNotificationRoutePath('/modules/forum?topic=$productId'), '/forum/t/$productId');
    expect(storefrontNotificationRoutePath('/en/modules/forum?category=$productId&topic=$productId'), '/forum/t/$productId');
    expect(storefrontNotificationRoutePath('/modules/forum?category=$productId'), '/forum/c/$productId');
    expect(storefrontNotificationRoutePath('/modules/forum'), '/forum');
    expect(storefrontNotificationRoutePath('/forum?topic=$productId'), '/forum/t/$productId');
    // A reply without its topic has no mobile anchor; non-canonical ids and
    // unknown selectors fail closed instead of guessing.
    expect(storefrontNotificationRoutePath('/modules/forum?reply=$productId'), isNull);
    expect(storefrontNotificationRoutePath('/modules/forum?topic=deadbeef'), isNull);
    expect(storefrontNotificationRoutePath('/modules/forum?category=c1&topic=t1'), isNull);
    expect(storefrontNotificationRoutePath('/modules/forum/t/$productId'), isNull);
    // Owner targets whose module surface is not mounted fail closed.
    expect(storefrontNotificationRoutePath('/messages?c=1'), isNull);
    expect(storefrontNotificationRoutePath('/modules/groups?invitation=x'), isNull);
    expect(storefrontNotificationRoutePath('/notifications'), isNull);
    // Hostile inputs fail closed before any mapping.
    expect(storefrontNotificationRoutePath(''), isNull);
    expect(storefrontNotificationRoutePath('  '), isNull);
    expect(storefrontNotificationRoutePath('//evil.test/blog'), isNull);
    expect(storefrontNotificationRoutePath('https://evil.test/blog'), isNull);
    expect(storefrontNotificationRoutePath('/blog#frag'), isNull);
    expect(storefrontNotificationRoutePath('/blog/../orders'), isNull);
    expect(storefrontNotificationRoutePath('/blog//evil'), isNull);
    expect(storefrontNotificationRoutePath('javascript:alert(1)'), isNull);
  });

  testWidgets('notifications inbox and group mount through the storefront host', (tester) async {
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, 
      catalogRepository: const _FakeStorefrontCatalogRepository(),
      blogRepository: const _FakeBlogRepository(),
      notificationRepository: const _FakeNotificationRepository(),
    );
    await tester.pumpWidget(ProviderScope(
      overrides: [storefrontSecureStorageProvider.overrideWithValue(MemoryStorefrontStorage())],
      child: MaterialApp.router(routerConfig: router),
    ));
    await tester.pumpAndSettle();

    await tester.ensureVisible(find.text('/notifications'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('/notifications'));
    await tester.pumpAndSettle();
    expect(find.text('Your inbox is clear.'), findsOneWidget);

    router.go('$notificationsPath/${Uri.encodeComponent('forum:topic-1')}');
    await tester.pumpAndSettle();
    expect(find.text('No notifications in this group.'), findsOneWidget);
    expect(find.text('Mark read'), findsOneWidget);

    router.go(homePath);
    await tester.pumpAndSettle();
    router.go('$storefrontModulesRootPath/notifications');
    await tester.pumpAndSettle();
    expect(find.text('Your inbox is clear.'), findsOneWidget);
  });

  testWidgets('profiles directory and detail mount through the storefront host', (tester) async {
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, 
      catalogRepository: const _FakeStorefrontCatalogRepository(),
      blogRepository: const _FakeBlogRepository(),
      profilesRepository: const _FakeProfilesRepository(),
    );
    await tester.pumpWidget(ProviderScope(
      overrides: [storefrontSecureStorageProvider.overrideWithValue(MemoryStorefrontStorage())],
      child: MaterialApp.router(routerConfig: router),
    ));
    await tester.pumpAndSettle();

    await tester.ensureVisible(find.text('/profiles'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('/profiles'));
    await tester.pumpAndSettle();
    expect(
      find.text('Open a profile by handle and follow people whose updates you want to see.'),
      findsOneWidget,
    );

    router.go(storefrontProfilesDetailPath('alice'));
    await tester.pumpAndSettle();
    expect(find.text('Alice A'), findsOneWidget);
    expect(find.text('Sign in to follow this profile.'), findsOneWidget);

    router.go(homePath);
    await tester.pumpAndSettle();
    router.go('$storefrontModulesRootPath/profiles');
    await tester.pumpAndSettle();
    expect(
      find.text('Open a profile by handle and follow people whose updates you want to see.'),
      findsOneWidget,
    );
  });

  testWidgets('pricing atlas mounts through the storefront host', (tester) async {
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, 
      catalogRepository: const _FakeStorefrontCatalogRepository(),
      blogRepository: const _FakeBlogRepository(),
      pricingRepository: const _FakePricingRepository(),
    );
    await tester.pumpWidget(ProviderScope(
      overrides: [storefrontSecureStorageProvider.overrideWithValue(MemoryStorefrontStorage())],
      child: MaterialApp.router(routerConfig: router),
    ));
    await tester.pumpAndSettle();

    await tester.ensureVisible(find.text('/pricing'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('/pricing'));
    await tester.pumpAndSettle();
    expect(find.text('Public pricing atlas from the pricing module'), findsOneWidget);
    expect(find.text('No products found'), findsOneWidget);

    router.go(homePath);
    await tester.pumpAndSettle();
    router.go('$storefrontModulesRootPath/pricing');
    await tester.pumpAndSettle();
    expect(find.text('Public pricing atlas from the pricing module'), findsOneWidget);
  });

  testWidgets('forum overview, feed and thread mount through the storefront host',
      (tester) async {
    const topicId = '11111111-1111-4111-8111-111111111111';
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, 
      catalogRepository: const _FakeStorefrontCatalogRepository(),
      blogRepository: const _FakeBlogRepository(),
      forumRepository: const _FakeForumRepository(),
    );
    await tester.pumpWidget(ProviderScope(
      overrides: [storefrontSecureStorageProvider.overrideWithValue(MemoryStorefrontStorage())],
      child: MaterialApp.router(routerConfig: router),
    ));
    await tester.pumpAndSettle();

    await tester.ensureVisible(find.text('/forum'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('/forum'));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('forum-categories')), findsOneWidget);
    expect(find.text('General'), findsOneWidget);

    await tester.tap(find.byKey(const Key('forum-category-card-root-1')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('forum-topics')), findsOneWidget);
    expect(find.text('Hello world'), findsOneWidget);

    await tester.tap(find.byKey(const Key('forum-topic-card-topic-1')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('forum-topic')), findsOneWidget);
    expect(find.text('Thread one'), findsOneWidget);

    // The composer routes mount from the feed and the thread.
    await tester.tap(find.byKey(const Key('forum-new-topic')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('forum-new-topic')), findsOneWidget);
    expect(find.text('New Topic'), findsOneWidget);
    await tester.tap(find.byKey(const Key('forum-cancel')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('forum-topics')), findsOneWidget);

    await tester.tap(find.byKey(const Key('forum-topic-card-topic-1')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('forum-reply-to-topic')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('forum-reply')), findsOneWidget);
    expect(find.text('Replying to: Thread one'), findsOneWidget);

    // The module alias and an owner notification deep link canonicalize
    // onto the mounted forum routes.
    router.go(homePath);
    await tester.pumpAndSettle();
    router.go('$storefrontModulesRootPath/forum');
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('forum-categories')), findsOneWidget);

    router.go('$storefrontModulesRootPath/forum?topic=$topicId');
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('forum-topic')), findsOneWidget);
    expect(find.text('Thread one'), findsOneWidget);
  });

  testWidgets('canonical storefront deep links mount mobile product and blog surfaces', (tester) async {
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, catalogRepository: const _FakeStorefrontCatalogRepository(),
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
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, catalogRepository: const _FakeStorefrontCatalogRepository(), searchRepository: search);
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
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, checkoutRepository: checkout);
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
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, checkoutRepository: checkout, orderRepository: const _GuestOrderRepository());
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
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, checkoutRepository: checkout);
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
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, checkoutRepository: checkout);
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
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository);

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

  testWidgets('renders an assigned home landing in place of the registry tiles', (
    tester,
  ) async {
    final router = buildStorefrontRouter(
      pagesRepository: const _HomeLandingPagesRepository(),
    );

    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontSecureStorageProvider.overrideWithValue(MemoryStorefrontStorage()),
        ],
        child: MaterialApp.router(routerConfig: router),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Welcome to the sale'), findsOneWidget);
    expect(find.byKey(const Key('home-landing')), findsOneWidget);
    expect(find.text('Mobile storefront host'), findsNothing);
    expect(find.text('Storefront modules'), findsNothing);
  });

  testWidgets('an invalid brand selector fails closed like the web not-found route', (
    tester,
  ) async {
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository);

    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontSecureStorageProvider.overrideWithValue(MemoryStorefrontStorage()),
        ],
        child: MaterialApp.router(routerConfig: router),
      ),
    );
    await tester.pumpAndSettle();

    router.go('$productsPath?brand_id=nope');
    await tester.pumpAndSettle();

    expect(find.text('Page not found'), findsOneWidget);
    expect(
      find.text("Sorry, the page you are looking for doesn't exist, was removed, or is temporarily unavailable."),
      findsOneWidget,
    );
    expect(find.text('Storefront Home'), findsOneWidget);
  });

  testWidgets('a failed home read preserves the built-in registry home', (
    tester,
  ) async {
    final router = buildStorefrontRouter(
      pagesRepository: const _FailingPagesRepository(),
    );

    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontSecureStorageProvider.overrideWithValue(MemoryStorefrontStorage()),
        ],
        child: MaterialApp.router(routerConfig: router),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Mobile storefront host'), findsOneWidget);
    expect(find.text('Storefront modules'), findsOneWidget);
    expect(find.byKey(const Key('home-landing')), findsNothing);
  });

  testWidgets('navigates to catalog and module placeholder routes', (
    tester,
  ) async {
    const catalogRepo = _FakeStorefrontCatalogRepository();
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, catalogRepository: catalogRepo, blogRepository: const _FakeBlogRepository());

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

  testWidgets('shop landing mounts the chrome and its catalog fallback', (tester) async {
    const catalogRepo = _FakeStorefrontCatalogRepository();
    final router = buildStorefrontRouter(
      pagesRepository: absentPagesRepository,
      catalogRepository: catalogRepo,
    );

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

    // The home registry links to the fixed `/shop` path.
    await tester.ensureVisible(find.text('Shop').last);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Shop').last);
    await tester.pumpAndSettle();

    expect(
      find.text('Explore our collection of products, variants, and curated bundles'),
      findsOneWidget,
    );
    expect(find.text('Search products in catalog...'), findsOneWidget);
    expect(find.text('Search catalog'), findsOneWidget);
    expect(find.text('Browse catalog'), findsOneWidget);

    // No published section: the fallback keeps the shop navigable with the
    // category entrances and the newest-products rail.
    expect(find.text('Shop by category'), findsOneWidget);
    expect(find.text('Gear'), findsOneWidget);
    expect(find.text('Recently published products'), findsOneWidget);
    expect(find.text('The published Shop page could not be loaded.'), findsNothing);
  });

  testWidgets('category pages carry category_id into the catalog chip', (tester) async {
    const catalogRepo = _FakeStorefrontCatalogRepository();
    final router = buildStorefrontRouter(
      pagesRepository: absentPagesRepository,
      catalogRepository: catalogRepo,
    );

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

    router.go('$productsPath?category_id=42010000-0000-4000-8000-000000000001');
    await tester.pumpAndSettle();
    expect(find.text('Category filter'), findsOneWidget);
    expect(find.text('Creator kit'), findsOneWidget);

    await tester.tap(find.text('Category filter'));
    await tester.pumpAndSettle();
    expect(find.text('Category filter'), findsNothing);
  });
}

class _FakeStorefrontCatalogRepository extends StorefrontCatalogRepository {
  const _FakeStorefrontCatalogRepository();

  @override
  Future<List<ShopCategoryOption>> shopCategoryOptions() async => const [
        ShopCategoryOption(
          value: '11111111-1111-4111-8111-111111111111',
          name: 'Gear',
          label: 'Gear',
          parentId: null,
          parentBroken: false,
          imageUrl: null,
        ),
      ];

  @override
  Future<StorefrontCatalogPage> categoryCatalog(
          {int page = 1, int perPage = 12, String? brandId, String? categoryId}) =>
      catalog(page: page, perPage: perPage, brandId: brandId);

  @override
  Future<List<StorefrontBrand>> brands() async => const [];

  @override
  Future<StorefrontBrandDetail?> brand(String slug) async => null;

  @override
  Future<StorefrontBrandDirectory?> brandDirectory({String search = ''}) async => null;

  @override
  Future<List<StorefrontProductSummary>> sameBrandProducts(
      {required String brandId, required String excludeProductId}) async => const [];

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
  @override
  Future<String> createBlogComment({
    required String postId,
    required String content,
    required String commandId,
    String? parentCommentId,
  }) async =>
      'comment-1';
}

class _FakeProfilesRepository implements ProfilesRepository {
  const _FakeProfilesRepository();

  @override
  Future<ProfileDetail?> profileByHandle(String handle) async => ProfileDetail(
        userId: 'user-1',
        handle: handle,
        displayName: 'Alice A',
        bio: 'Hello',
        tags: const <String>['rust'],
        visibility: ProfileVisibility.publicProfile,
      );

  @override
  Future<String?> viewerUserId() async => null;

  @override
  Future<FollowState> followState(String userId) async =>
      FollowState(userId: userId, following: false);

  @override
  Future<FollowState> setFollow(
    String userId, {
    required bool following,
    String? expectedRevision,
    required String idempotencyKey,
  }) async =>
      FollowState(userId: userId, following: following, revision: '1');
}

class _FakePricingRepository implements PricingRepository {
  const _FakePricingRepository();

  @override
  Future<PricingData> load(PricingQuery query) async => PricingData(
        products: const PricingProductList(
          items: <PricingProductListItem>[],
          total: 0,
          page: 1,
          perPage: 8,
          hasNext: false,
        ),
        selectedHandle: null,
        selectedProduct: null,
        availableChannels: const <PricingChannelOption>[],
        activePriceLists: const <PricingPriceListOption>[],
      );
}

class _FakeForumRepository implements ForumRepository {
  const _FakeForumRepository();

  @override
  Future<ForumCategoryPage> fetchAllCategories() async =>
      const ForumCategoryPage(
        items: <ForumCategory>[
          ForumCategory(
            id: 'root-1',
            effectiveLocale: 'en',
            name: 'General',
            slug: 'general',
            description: 'Talk',
            icon: null,
            color: '#3b82f6',
            parentId: null,
            topicCount: 1,
            replyCount: 0,
          ),
        ],
        total: 1,
      );

  @override
  Future<ForumTopicPage> fetchTopics({
    String? categoryId,
    String? after,
    ForumTopicOrder order = ForumTopicOrder.latest,
    bool solvedOnly = false,
    String? search,
  }) async =>
      const ForumTopicPage(
        items: <ForumTopicItem>[
          ForumTopicItem(
            id: 'topic-1',
            effectiveLocale: 'en',
            categoryId: 'root-1',
            authorId: null,
            title: 'Hello world',
            slug: 'hello-world',
            status: 'open',
            isPinned: false,
            isLocked: false,
            replyCount: 0,
            createdAt: '2026-01-15T10:00:00Z',
            solutionReplyId: null,
            voteScore: null,
          ),
        ],
        nextCursor: null,
      );

  @override
  Future<ForumTopic?> fetchTopic({required String id}) async =>
      const ForumTopic(
        id: '11111111-1111-4111-8111-111111111111',
        effectiveLocale: 'en',
        categoryId: 'root-1',
        authorId: null,
        title: 'Thread one',
        slug: 'thread-one',
        bodyPlainText: 'Opening post body',
        status: 'open',
        tags: <String>[],
        isPinned: false,
        isLocked: false,
        replyCount: 0,
        createdAt: '2026-01-15T10:00:00Z',
        updatedAt: '2026-01-15T10:00:00Z',
      );

  @override
  Future<ForumReplyPage> fetchReplies({
    required String topicId,
    String? after,
  }) async =>
      const ForumReplyPage(items: <ForumReply>[], nextCursor: null);

  @override
  Future<List<ForumMemberCard>> fetchMemberCards({
    required List<String> userIds,
  }) async =>
      const <ForumMemberCard>[];

  @override
  Future<String> createForumTopic({
    required String categoryId,
    required String title,
    required String body,
  }) async =>
      '11111111-1111-4111-8111-111111111111';

  @override
  Future<String> createForumReply({
    required String topicId,
    required String content,
  }) async =>
      'reply-1';

  @override
  Future<void> markTopicRead({required String topicId}) async {}
}

class _FakeNotificationRepository implements NotificationRepository {
  const _FakeNotificationRepository();
  @override
  Future<int> unreadCount() async => 0;
  @override
  Future<NotificationGroupPage> groupSummaries({String? cursor}) async =>
      const NotificationGroupPage(groups: [], nextCursor: null, hasMore: false);
  @override
  Future<NotificationGroupItemsPage> groupItems(
    String groupKey, {
    NotificationItemState? state,
    String? cursor,
  }) async =>
      const NotificationGroupItemsPage(items: [], nextCursor: null, hasMore: false);
  @override
  Future<NotificationGroupStatePage> applyGroupState(
    String groupKey,
    NotificationGroupStateAction action, {
    String? cursor,
    required String idempotencyKey,
  }) async =>
      const NotificationGroupStatePage(scanned: 0, changed: 0, nextCursor: null, hasMore: false);
  @override
  Future<NotificationOpenAuthorization> authorizeOpen(String notificationId) async =>
      const NotificationOpenAuthorization(decision: NotificationOpenDecision.unavailable);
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


class _HomeLandingPagesRepository implements PagesRepository {
  const _HomeLandingPagesRepository();

  @override
  Future<PublishedPage?> page(String slug) async => null;

  @override
  Future<PublishedLanding?> sectionHome(String section) async => null;

  @override
  Future<PublishedHomePage?> home() async => const PublishedHomePage(
        title: 'Home',
        description: null,
        landing: PublishedLanding(
          locale: 'en',
          html: '<h1>Welcome to the sale</h1>',
          css: '',
          artifactHash: 'artifact',
        ),
      );
}

class _FailingPagesRepository implements PagesRepository {
  const _FailingPagesRepository();

  @override
  Future<PublishedPage?> page(String slug) async => throw Exception('offline');

  @override
  Future<PublishedLanding?> sectionHome(String section) async =>
      throw Exception('offline');

  @override
  Future<PublishedHomePage?> home() async => throw Exception('offline');
}
