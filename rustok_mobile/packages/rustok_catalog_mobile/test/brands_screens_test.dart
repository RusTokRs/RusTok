import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';

class _BrandsRepository extends StorefrontCatalogRepository {
  _BrandsRepository({this.brands = const [], this.brand, this.catalogPage, this.failDirectory = false});

  @override
  Future<List<ShopCategoryOption>> shopCategoryOptions() async => const [];

  final List<StorefrontBrand> brands;
  final StorefrontBrandDetail? brand;
  final StorefrontCatalogPage? catalogPage;
  final bool failDirectory;

  @override
  Future<List<StorefrontBrand>> brands() async {
    if (failDirectory) throw Exception('offline');
    return brands;
  }

  @override
  Future<StorefrontBrandDetail?> brand(String slug) async {
    if (brand == null) return null;
    if (brand!.slug != slug) return null;
    return brand;
  }

  @override
  Future<StorefrontBrandDirectory?> brandDirectory({String search = ''}) async => null;

  @override
  Future<List<StorefrontProductSummary>> sameBrandProducts(
      {required String brandId, required String excludeProductId}) async => const [];

  @override
  Future<StorefrontCatalogPage> catalog({int page = 1, int perPage = 12, String? brandId}) async {
    if (catalogPage == null) throw Exception('offline');
    return catalogPage!;
  }

  @override
  Future<StorefrontProductDetail?> product({String? id, String? handle}) async => null;

  @override
  Future<List<StorefrontProductSummary>> featuredProducts() async => const [];
}

const _acme = StorefrontBrand(
  id: 'brand-1',
  slug: 'acme',
  name: 'Acme',
  description: 'Maker of things',
  websiteUrl: 'https://acme.test',
);

Widget _host(StorefrontCatalogRepository repository, {BrandsScreen? directory, BrandScreen? detail}) =>
    ProviderScope(
      overrides: [storefrontCatalogRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(home: directory ?? detail!),
    );

void main() {
  testWidgets('brand directory renders the web copy and opens a brand', (tester) async {
    var opened = '';
    await tester.pumpWidget(_host(
      _BrandsRepository(brands: const [_acme]),
      directory: BrandsScreen(onHome: () {}, onOpenBrand: (slug) => opened = slug),
    ));
    await tester.pumpAndSettle();

    expect(find.text('Brand Directory'), findsOneWidget);
    expect(find.text('All official brands, manufacturers, and collaboration partners available across our catalog.'),
        findsOneWidget);
    expect(find.text('Acme'), findsOneWidget);
    expect(find.text('View products'), findsOneWidget);
    expect(find.text('The brand directory is temporarily unavailable.'), findsNothing);

    await tester.tap(find.text('Acme'));
    expect(opened, 'acme');
  });

  testWidgets('a failed directory read is unavailable, an empty one is the empty state', (tester) async {
    await tester.pumpWidget(_host(
      _BrandsRepository(failDirectory: true),
      directory: BrandsScreen(onHome: () {}, onOpenBrand: (_) {}),
    ));
    await tester.pumpAndSettle();
    expect(find.text('The brand directory is temporarily unavailable.'), findsOneWidget);
    expect(find.text('No brands found'), findsNothing);

    await tester.pumpWidget(_host(
      _BrandsRepository(brands: const []),
      directory: BrandsScreen(onHome: () {}, onOpenBrand: (_) {}),
    ));
    await tester.pumpAndSettle();
    expect(find.text('No brands found'), findsOneWidget);
    expect(find.text('There are no registered brands matching the selection.'), findsOneWidget);
    expect(find.text('The brand directory is temporarily unavailable.'), findsNothing);
  });

  testWidgets('brand detail shows the hero, the product grid and the total', (tester) async {
    var openedProduct = '';
    await tester.pumpWidget(_host(
      _BrandsRepository(
        brand: const StorefrontBrandDetail(
          id: 'brand-1',
          slug: 'acme',
          name: 'Acme',
          isActive: true,
          description: 'Maker of things',
          websiteUrl: 'https://acme.test',
        ),
        catalogPage: const StorefrontCatalogPage(
          items: [StorefrontProductSummary(id: 'p1', title: 'By Acme', description: '', priceLabel: '10 USD')],
          page: 1,
          perPage: 24,
          total: 1,
          hasNext: false,
        ),
      ),
      detail: BrandScreen(
        slug: 'acme',
        onHome: () {},
        onOpenDirectory: () {},
        onOpenProduct: (product) => openedProduct = product.id,
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.text('Acme'), findsWidgets);
    expect(find.text('Official Brand'), findsOneWidget);
    expect(find.text('Official Website'), findsOneWidget);
    expect(find.text('Brand Products'), findsOneWidget);
    expect(find.text('1 products'), findsOneWidget);
    expect(find.text('By Acme'), findsOneWidget);
    expect(find.text('The catalog is temporarily unavailable. Try again later.'), findsNothing);

    await tester.tap(find.text('By Acme'));
    expect(openedProduct, 'p1');
  });

  testWidgets('brand detail separates not-found from a failed products read', (tester) async {
    await tester.pumpWidget(_host(
      _BrandsRepository(),
      detail: BrandScreen(slug: 'missing', onHome: () {}, onOpenDirectory: () {}, onOpenProduct: (_) {}),
    ));
    await tester.pumpAndSettle();
    expect(find.text('Brand not found'), findsOneWidget);
    expect(find.text('The catalog is temporarily unavailable. Try again later.'), findsNothing);

    await tester.pumpWidget(_host(
      _BrandsRepository(
        brand: const StorefrontBrandDetail(id: 'brand-1', slug: 'acme', name: 'Acme', isActive: true),
      ),
      detail: BrandScreen(slug: 'acme', onHome: () {}, onOpenDirectory: () {}, onOpenProduct: (_) {}),
    ));
    await tester.pumpAndSettle();
    expect(find.text('Brand Products'), findsOneWidget);
    expect(find.text('The catalog is temporarily unavailable. Try again later.'), findsOneWidget);
  });
}
