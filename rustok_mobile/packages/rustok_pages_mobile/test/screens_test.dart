// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_pages_mobile/rustok_pages_mobile.dart';

class _FakePagesRepository implements PagesRepository {
  _FakePagesRepository([this.page]);

  PublishedPage? page;
  Object? failure;
  int reads = 0;
  String? lastSlug;

  @override
  Future<PublishedPage?> page(String slug) async {
    reads += 1;
    lastSlug = slug;
    final error = failure;
    if (error != null) throw error;
    return page;
  }

  @override
  Future<PublishedHomePage?> home() async => null;

  @override
  Future<PublishedLanding?> sectionHome(String section) async {
    final error = sectionFailure;
    if (error != null) throw error;
    return landing;
  }

  PublishedLanding? landing;
  Object? sectionFailure;
}

PublishedPage published({String html = '<h1>Spring sale</h1><p>Two lines.</p>'}) =>
    PublishedPage(
      id: 'page-1',
      version: 2,
      status: 'published',
      effectiveLocale: 'en',
      translation: const PageTranslation(
        locale: 'en',
        title: 'Spring sale',
        slug: 'spring-sale',
        metaTitle: 'Spring',
        metaDescription: null,
      ),
      landing: PublishedLanding(
        locale: 'en',
        html: html,
        css: '',
        artifactHash: 'a'.repeat(64),
      ),
    );

Widget decorationHost(
  PagesRepository repository, {
  Widget fallback = const Text('SHOP FALLBACK'),
  Widget Function(VoidCallback onRetry)? unavailable,
  ShopCatalogBlocks? shopCatalog,
}) =>
    ProviderScope(
      overrides: [pagesRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(
        home: Scaffold(
          body: SectionHomeDecoration(
            section: 'SHOP',
            onOpenPath: (_) {},
            fallback: fallback,
            unavailable: unavailable ?? (onRetry) => const Text('SHOP UNAVAILABLE'),
            shopCatalog: shopCatalog,
          ),
        ),
      ),
    );

Widget host(PagesRepository repository, {ValueChanged<String>? onOpenPath}) =>
    ProviderScope(
      overrides: [pagesRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(
        home: PageScreen(slug: 'spring-sale', onBack: () {}, onOpenPath: onOpenPath ?? (_) {}),
      ),
    );

void main() {
  testWidgets('a published page renders its landing markup natively', (tester) async {
    await tester.pumpWidget(host(_FakePagesRepository(published())));

    expect(find.byKey(const Key('page-screen')), findsOneWidget);
    expect(find.byKey(const Key('page-not-found')), findsNothing);
    expect(find.text('Spring sale'), findsWidgets);
    expect(find.text('Two lines.'), findsOneWidget);
    // The reviewed markup arrives as structured widgets, not raw HTML.
    expect(find.byType(Text), findsWidgets);
  });

  testWidgets('draft or landing-less pages resolve to not-found copy verbatim',
      (tester) async {
    final draft = published();
    final repository = _FakePagesRepository(PublishedPage(
      id: draft.id,
      version: draft.version,
      status: 'draft',
      effectiveLocale: draft.effectiveLocale,
      translation: draft.translation,
      landing: draft.landing,
    ));
    await tester.pumpWidget(host(repository));

    expect(find.byKey(const Key('page-not-found')), findsOneWidget);
    expect(find.text('Page not found'), findsOneWidget);
    expect(find.text("Sorry, the page you are looking for doesn't exist, was removed, or is temporarily unavailable."), findsOneWidget);
    expect(find.text('Storefront Home'), findsOneWidget);
    expect(find.text('Search Catalog'), findsOneWidget);
  });

  testWidgets('not-found actions route through the host resolver', (tester) async {
    final opened = <String>[];
    await tester.pumpWidget(host(
      _FakePagesRepository(null),
      onOpenPath: opened.add,
    ));
    await tester.pumpAndSettle();

    await tester.tap(find.text('Storefront Home'));
    await tester.tap(find.text('Search Catalog'));
    expect(opened, ['/', '/search']);
  });

  testWidgets('a failed read shows the error route copy and retries on demand',
      (tester) async {
    final repository = _FakePagesRepository()..failure = Exception('offline');
    await tester.pumpWidget(host(repository));
    expect(find.byKey(const Key('page-error')), findsOneWidget);
    expect(find.text('Something went wrong'), findsOneWidget);
    expect(find.text('We could not complete your request. Please try again.'), findsOneWidget);

    repository.failure = null;
    repository.page = published();
    await tester.tap(find.byKey(const Key('page-retry')));
    await tester.pumpAndSettle();

    expect(find.byKey(const Key('page-error')), findsNothing);
    expect(find.text('Two lines.'), findsOneWidget);
  });

  testWidgets('landing links hand internal paths to the host resolver', (tester) async {
    final opened = <String>[];
    await tester.pumpWidget(host(
      _FakePagesRepository(published(html: '<a href="/pages/about">About</a>')),
      onOpenPath: opened.add,
    ));
    await tester.pumpAndSettle();

    await tester.tap(find.text('About'));
    expect(opened, ['/pages/about']);
  });

  testWidgets('a published section landing renders through the structural renderer',
      (tester) async {
    final repository = _FakePagesRepository()
      ..landing = const PublishedLanding(
        locale: 'en',
        html: '<h1>Published shop</h1><a href="/products?category_id=42010000-0000-4000-8000-000000000001">Gear</a>',
        css: '',
        artifactHash: 'artifact',
      );
    await tester.pumpWidget(decorationHost(repository));
    await tester.pumpAndSettle();

    expect(find.text('Published shop'), findsOneWidget);
    expect(find.text('Gear'), findsOneWidget);
    expect(find.text('SHOP FALLBACK'), findsNothing);
    expect(find.text('SHOP UNAVAILABLE'), findsNothing);
  });

  testWidgets('a missing or empty landing falls back without an error state',
      (tester) async {
    await tester.pumpWidget(decorationHost(_FakePagesRepository()));
    await tester.pumpAndSettle();
    expect(find.text('SHOP FALLBACK'), findsOneWidget);
    expect(find.text('SHOP UNAVAILABLE'), findsNothing);
    expect(find.byType(CircularProgressIndicator), findsNothing);

    // An empty landing is still absence, not a rendered blank page.
    final empty = _FakePagesRepository()
      ..landing = const PublishedLanding(
        locale: 'en',
        html: '   ',
        css: '',
        artifactHash: 'artifact',
      );
    await tester.pumpWidget(decorationHost(empty));
    await tester.pumpAndSettle();
    expect(find.text('SHOP FALLBACK'), findsOneWidget);
  });

  testWidgets('a failed section read surfaces unavailable and retries on demand',
      (tester) async {
    final repository = _FakePagesRepository()
      ..sectionFailure = Exception('offline');
    await tester.pumpWidget(decorationHost(
      repository,
      unavailable: (onRetry) => TextButton(
        onPressed: onRetry,
        child: const Text('SHOP UNAVAILABLE'),
      ),
    ));
    await tester.pumpAndSettle();
    expect(find.text('SHOP UNAVAILABLE'), findsOneWidget);
    expect(find.text('SHOP FALLBACK'), findsNothing);

    repository.sectionFailure = null;
    repository.landing = const PublishedLanding(
      locale: 'en',
      html: '<h1>Recovered shop</h1>',
      css: '',
      artifactHash: 'artifact',
    );
    await tester.tap(find.text('SHOP UNAVAILABLE'));
    await tester.pumpAndSettle();
    expect(find.text('Recovered shop'), findsOneWidget);
    expect(find.text('SHOP UNAVAILABLE'), findsNothing);
  });
}
