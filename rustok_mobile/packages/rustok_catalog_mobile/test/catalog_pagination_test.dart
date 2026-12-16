import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';

void main() {
  const first = StorefrontProductSummary(id: 'first', title: 'First', description: 'One', priceLabel: '1 USD');
  const second = StorefrontProductSummary(id: 'second', title: 'Second', description: 'Two', priceLabel: '2 USD');
  StorefrontCatalogPage page(int page, List<StorefrontProductSummary> items, {int total = 2, bool hasNext = false}) =>
    StorefrontCatalogPage(items: items, page: page, perPage: 12, total: total, hasNext: hasNext);

  Future<void> mount(WidgetTester tester, _Catalog repository, Widget screen) async {
    await tester.pumpWidget(ProviderScope(overrides: [storefrontCatalogRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(home: Scaffold(body: screen))));
    await tester.pumpAndSettle();
  }

  testWidgets('failed pagination preserves products and retries the same page', (tester) async {
    final repository = _Catalog();
    repository.cataloger = (number) async {
      if (number == 1) return page(1, [first], hasNext: true);
      if (repository.failPage) throw StateError('network');
      return page(2, [second]);
    };
    repository.failPage = true;
    await mount(tester, repository, const StorefrontCatalogScreen());
    expect(find.text('First'), findsOneWidget);
    await tester.tap(find.text('Load more'));
    await tester.pumpAndSettle();
    expect(find.text('First'), findsOneWidget);
    expect(find.text('Catalog is unavailable'), findsOneWidget);
    expect(repository.pages, [1, 2]);
    repository.failPage = false;
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(find.text('Second'), findsOneWidget);
    expect(repository.pages, [1, 2, 2]);
    expect(find.text('Load more'), findsNothing);
  });

  testWidgets('empty and failed catalog are distinct and refresh preserves prior products on failure', (tester) async {
    final repository = _Catalog();
    repository.cataloger = (number) async => page(number, [], total: 0);
    await mount(tester, repository, const StorefrontCatalogScreen());
    expect(find.text('Catalog is empty'), findsOneWidget);
    expect(find.text('Catalog is unavailable'), findsNothing);
    repository.cataloger = (number) async {
      if (repository.failPage) throw StateError('network');
      return page(number, [first], total: 1);
    };
    await tester.drag(find.byType(ListView), const Offset(0, 400));
    await tester.pumpAndSettle();
    expect(find.text('First'), findsOneWidget);
    repository.failPage = true;
    await tester.drag(find.byType(ListView), const Offset(0, 400));
    await tester.pumpAndSettle();
    expect(find.text('First'), findsOneWidget);
    expect(find.text('Catalog is unavailable'), findsOneWidget);
    repository.failPage = false;
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(repository.pages, [1, 1, 1, 1]);
    expect(find.text('First'), findsOneWidget);
  });

  testWidgets('overlapping catalog pages are deduplicated and retain a single card', (tester) async {
    final repository = _Catalog()..cataloger = (number) async => number == 1
      ? page(1, [first], hasNext: true) : page(2, [first, second]);
    await mount(tester, repository, const StorefrontCatalogScreen());
    await tester.tap(find.text('Load more'));
    await tester.pumpAndSettle();
    expect(find.text('First'), findsOneWidget);
    expect(find.text('Second'), findsOneWidget);
  });

  testWidgets('catalog list opens product options without inventing a variant', (tester) async {
    final repository = _Catalog()..cataloger = (number) async => page(number, [first], total: 1);
    StorefrontProductSummary? opened;
    await mount(tester, repository, StorefrontCatalogScreen(onOpenProduct: (item) => opened = item));
    final select = find.widgetWithText(FilledButton, 'Select option');
    expect(tester.widget<FilledButton>(select).onPressed, isNotNull);
    await tester.tap(select);
    expect(opened?.id, 'first');
    expect(repository.added, isEmpty);
  });

  testWidgets('stale product responses cannot replace the current detail', (tester) async {
    final repository = _Catalog();
    final old = Completer<StorefrontProductDetail?>();
    repository.producter = (id, handle) => id == 'old' ? old.future : Future.value(_detail('new'));
    await tester.pumpWidget(ProviderScope(overrides: [storefrontCatalogRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(home: Scaffold(body: StorefrontProductScreen(id: 'old', onBack: () {})))));
    await tester.pump();
    await tester.pumpWidget(ProviderScope(overrides: [storefrontCatalogRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(home: Scaffold(body: StorefrontProductScreen(id: 'new', onBack: () {})))));
    await tester.pumpAndSettle();
    expect(find.text('new'), findsOneWidget);
    old.complete(_detail('old'));
    await tester.pumpAndSettle();
    expect(find.text('new'), findsOneWidget);
    expect(find.text('old'), findsNothing);
  });

  testWidgets('product errors, missing products and missing variants remain distinct', (tester) async {
    final repository = _Catalog();
    repository.producter = (id, handle) => throw StateError('sync failure');
    await mount(tester, repository, StorefrontProductScreen(id: 'first', onBack: () {}));
    expect(find.text('Product is unavailable'), findsOneWidget);
    expect(find.text('Product not found'), findsNothing);
    repository.producter = (id, handle) async => null;
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(find.text('Product not found'), findsOneWidget);
    expect(find.text('Back to catalog'), findsOneWidget);
    repository.producter = (id, handle) async => _detail('empty', variants: const []);
    await tester.pumpWidget(const SizedBox.shrink());
    await mount(tester, repository, StorefrontProductScreen(id: 'empty', onBack: () {}));
    expect(find.text('No variants are available.'), findsOneWidget);
    expect(find.text('Add to cart'), findsNothing);
  });

  testWidgets('out-of-stock variants remain visible but cannot be added', (tester) async {
    final repository = _Catalog()..producter = (id, handle) async => _detail(id!, variants: const [
      StorefrontProductVariant(id: 'variant', title: 'Unavailable option', inStock: false, priceLabel: '1 USD')]);
    await mount(tester, repository, StorefrontProductScreen(id: 'product', onBack: () {}));
    expect(find.text('All variants are unavailable.'), findsOneWidget);
    expect(find.text('Unavailable option'), findsOneWidget);
    expect(tester.widget<FilledButton>(find.ancestor(of: find.text('Unavailable'),
      matching: find.byWidgetPredicate((widget) => widget is FilledButton))).onPressed, isNull);
    expect(repository.added, isEmpty);
  });

  testWidgets('an old add cannot clear a new product busy state or show its success', (tester) async {
    final repository = _Catalog();
    final old = Completer<StorefrontCartWriteResult>();
    final current = Completer<StorefrontCartWriteResult>();
    repository.producter = (id, handle) async => _detail(id!, variants: [StorefrontProductVariant(
      id: '$id-variant', title: '$id option', inStock: true, priceLabel: '1 USD')]);
    repository.adder = (draft) => draft.variantId == 'old-variant' ? old.future : current.future;
    await mount(tester, repository, StorefrontProductScreen(id: 'old', onBack: () {}));
    await tester.tap(find.text('Add to cart'));
    await tester.pump();
    await tester.pumpWidget(ProviderScope(overrides: [storefrontCatalogRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(home: Scaffold(body: StorefrontProductScreen(id: 'new', onBack: () {})))));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Add to cart'));
    await tester.pump();
    old.complete(const StorefrontCartWriteResult(cartId: 'cart', lines: []));
    await tester.pump();
    expect(find.text('Added to cart'), findsNothing);
    expect(tester.widget<FilledButton>(find.ancestor(of: find.text('Add to cart'),
      matching: find.byWidgetPredicate((widget) => widget is FilledButton))).onPressed, isNull);
    current.complete(const StorefrontCartWriteResult(cartId: 'cart', lines: []));
    await tester.pumpAndSettle();
    expect(find.text('Added to cart'), findsOneWidget);
  });
}

StorefrontProductDetail _detail(String id, {List<StorefrontProductVariant>? variants}) => StorefrontProductDetail(
  id: id, title: id, variants: variants ?? const [StorefrontProductVariant(id: 'variant', title: 'Option', inStock: true, priceLabel: '1 USD')]);

class _Catalog extends StorefrontCatalogRepository {
  _Catalog();

  @override
  Future<List<ShopCategoryOption>> shopCategoryOptions() async => const [];
  Future<StorefrontCatalogPage> Function(int)? cataloger;
  Future<StorefrontProductDetail?> Function(String?, String?)? producter;
  Future<StorefrontCartWriteResult> Function(StorefrontAddCartLineDraft)? adder;
  bool failPage = false;
  final pages = <int>[];
  final added = <String>[];

  @override
  Future<List<StorefrontProductSummary>> featuredProducts() async => [];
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
  Future<StorefrontCatalogPage> catalog({int page = 1, int perPage = 12, String? brandId}) async {
    pages.add(page);
    if (cataloger != null) return cataloger!(page);
    return StorefrontCatalogPage(items: const [], page: page, perPage: perPage, total: 0, hasNext: false);
  }
  @override
  Future<StorefrontProductDetail?> product({String? id, String? handle}) =>
    producter == null ? Future.value(null) : producter!(id, handle);
  @override
  Future<List<StorefrontCartLine>> cartLines() async => [];
  @override
  Future<StorefrontCartWriteResult> createCart(StorefrontCreateCartDraft draft) async => const StorefrontCartWriteResult(cartId: 'cart', lines: []);
  @override
  Future<StorefrontCartWriteResult> addCartLine(StorefrontAddCartLineDraft draft) async {
    added.add(draft.variantId);
    if (adder != null) return adder!(draft);
    return const StorefrontCartWriteResult(cartId: 'cart', lines: []);
  }
  @override
  Future<StorefrontCartWriteResult> updateCartLine(StorefrontUpdateCartLineDraft draft) async => const StorefrontCartWriteResult(cartId: 'cart', lines: []);
  @override
  Future<StorefrontCartWriteResult> removeCartLine(String lineId) async => const StorefrontCartWriteResult(cartId: 'cart', lines: []);
}
