import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';

void main() {
  testWidgets('catalog screen renders host-provided products', (tester) async {
    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(
            const _FakeCatalogRepository(),
          ),
        ],
        child: const MaterialApp(home: StorefrontCatalogScreen()),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Catalog'), findsOneWidget);
    expect(find.text('Starter hoodie'), findsOneWidget);
    expect(find.text('Featured'), findsOneWidget);
    expect(find.text('24.00 USD'), findsOneWidget);
  });

  testWidgets('cart screen renders customer cart lines', (tester) async {
    var openedCatalog = false;

    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(
            const _FakeCatalogRepository(),
          ),
        ],
        child: MaterialApp(
          home: StorefrontCartScreen(
            onContinueShopping: () => openedCatalog = true,
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(
      find.text('Customer checkout preview without admin affordances.'),
      findsOneWidget,
    );
    expect(find.text('Starter hoodie'), findsOneWidget);
    expect(find.text('1×'), findsOneWidget);
    expect(find.text('Order summary'), findsOneWidget);
    expect(find.text('Checkout'), findsOneWidget);

    await tester.tap(find.text('Continue shopping'));
    expect(openedCatalog, isTrue);
  });

  testWidgets('catalog brand directory renders copy, applies filters and submits search', (tester) async {
    final applied = <String?>[];
    var searched = '';
    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(
            const _DirectoryCatalogRepository(),
          ),
        ],
        child: MaterialApp(
          home: StorefrontCatalogScreen(
            initialBrandId: 'brand-1',
            initialBrandSearch: 'ac',
            onFilterBrand: applied.add,
            onBrandSearch: (value) => searched = value,
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    // The active-filter chip and the directory section coexist.
    expect(find.text('Brand filter'), findsOneWidget);
    expect(find.text('Brands'), findsOneWidget);
    expect(find.text('Acme'), findsOneWidget);
    expect(find.text('Globex'), findsOneWidget);
    expect(find.text('No matching brands.'), findsNothing);
    expect(find.text('More brands are available. Narrow your search to see them.'), findsOneWidget);

    await tester.tap(find.text('Brand filter'));
    expect(applied, [null]);

    await tester.tap(find.text('Acme'));
    expect(applied.last, 'brand-uuid');

    await tester.enterText(find.byType(TextField).first, 'glob');
    await tester.tap(find.text('Find brands'));
    await tester.pump();
    expect(searched, 'glob');
  });

  testWidgets('catalog brand directory empty state and hidden-on-failure states', (tester) async {
    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(
            const _EmptyDirectoryCatalogRepository(),
          ),
        ],
        child: const MaterialApp(home: StorefrontCatalogScreen()),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('No matching brands.'), findsOneWidget);
    expect(find.text('Brands'), findsOneWidget);

    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(
            const _FailingDirectoryCatalogRepository(),
          ),
        ],
        child: const MaterialApp(home: StorefrontCatalogScreen()),
      ),
    );
    await tester.pumpAndSettle();
    // A failed read hides the section entirely, like web's catch(() => null).
    expect(find.text('Brands'), findsNothing);
    expect(find.text('The brand directory is temporarily unavailable.'), findsNothing);
  });

  testWidgets('product detail shows the admitted brand line and the same-brand rail', (tester) async {
    var openedBrand = '';
    var openedProduct = '';
    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(
            const _BrandProductRepository(),
          ),
        ],
        child: MaterialApp(
          home: StorefrontProductScreen(
            id: 'product-1',
            onBack: () {},
            onOpenBrand: (brandId) => openedBrand = brandId,
            onOpenProduct: (product) => openedProduct = product.id,
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Brand:'), findsOneWidget);
    expect(find.text('Acme'), findsOneWidget);
    expect(find.text('Same brand'), findsOneWidget);
    expect(find.text('Sibling product'), findsOneWidget);

    await tester.tap(find.text('Acme'));
    expect(openedBrand, 'brand-uuid');
    await tester.tap(find.text('Sibling product'));
    expect(openedProduct, 'sibling-id');
  });

  testWidgets('the same-brand rail hides when the merchandising read fails', (tester) async {
    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(
            const _FailingSameBrandProductRepository(),
          ),
        ],
        child: MaterialApp(
          home: StorefrontProductScreen(id: 'product-1', onBack: () {}),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Brand:'), findsOneWidget);
    expect(find.text('Same brand'), findsNothing);
  });

  testWidgets('cart screen renders empty action', (tester) async {
    var openedCatalog = false;

    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(
            const _EmptyCatalogRepository(),
          ),
        ],
        child: MaterialApp(
          home: StorefrontCartScreen(
            onContinueShopping: () => openedCatalog = true,
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Cart is empty'), findsOneWidget);
    await tester.tap(find.text('Open catalog'));
    expect(openedCatalog, isTrue);
  });

  testWidgets('shop categories read the preview directory', (tester) async {
    final opened = <String>[];
    const root = ShopCategoryOption(
      value: '42010000-0000-4000-8000-000000000001',
      name: 'Root category',
      label: 'Root fallback',
      parentId: null,
      parentBroken: false,
      imageUrl: null,
    );
    const child = ShopCategoryOption(
      value: '42020000-0000-4000-8000-000000000002',
      name: 'Child category',
      label: 'Child fallback',
      parentId: '42010000-0000-4000-8000-000000000001',
      parentBroken: false,
      imageUrl: null,
    );
    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(
            const _ShopDirectoryRepository([root, child]),
          ),
        ],
        child: MaterialApp(
          home: Scaffold(
            body: ShopCategoriesBlock(onOpenCategory: opened.add),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Shop by category'), findsOneWidget);
    expect(find.text('Root category'), findsOneWidget);
    expect(find.text('Child category'), findsOneWidget);
    await tester.tap(find.text('Child category'));
    expect(opened, ['42020000-0000-4000-8000-000000000002']);
  });

  testWidgets('shop categories retry after a failed directory read', (tester) async {
    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(
            const _FailingShopRepository(),
          ),
        ],
        child: MaterialApp(
          home: Scaffold(
            body: ShopCategoriesBlock(onOpenCategory: _ignoreCategory),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Categories are temporarily unavailable.'), findsOneWidget);
    expect(find.text('Try again'), findsOneWidget);
    expect(find.text('Shop by category'), findsNothing);
    expect(find.byType(CircularProgressIndicator), findsNothing);
  });

  testWidgets('shop landing chrome submits the catalog search form', (tester) async {
    final searches = <String>[];
    final paths = <String>[];
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ShopScreen(
            onSearch: searches.add,
            onOpenPath: paths.add,
            decoration: const Text('LANDING'),
          ),
        ),
      ),
    );
    await tester.pump();

    expect(find.text('Shop'), findsOneWidget);
    expect(
      find.text('Explore our collection of products, variants, and curated bundles'),
      findsOneWidget,
    );
    expect(find.text('LANDING'), findsOneWidget);
    expect(paths, isEmpty);

    // An empty query never navigates.
    await tester.tap(find.text('Search catalog'));
    expect(searches, isEmpty);

    await tester.enterText(find.byType(TextField), '  lamp  ');
    await tester.tap(find.text('Search catalog'));
    expect(searches, ['lamp']);

    await tester.tap(find.text('Browse catalog'));
    expect(paths, ['/products']);
  });

  testWidgets('catalog category chips apply and clear through the host', (tester) async {
    final catalogCalls = <String?>[];
    final categoryCalls = <String?>[];
    final filters = <String?>[];
    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(
            _CategoryRecordingRepository(catalogCalls, categoryCalls),
          ),
        ],
        child: MaterialApp(
          home: Scaffold(
            body: StorefrontCatalogScreen(
              initialCategoryId: 'category-1',
              onFilterCategory: filters.add,
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Category filter'), findsOneWidget);
    expect(find.byIcon(Icons.close), findsOneWidget);
    expect(categoryCalls, ['category-1']);
    expect(catalogCalls, isEmpty);

    await tester.tap(find.byIcon(Icons.close));
    expect(filters, [null]);
  });

  testWidgets('category pages carry their authored category into the catalog', (tester) async {
    final catalogCalls = <String?>[];
    final categoryCalls = <String?>[];
    final repository = _CategoryRecordingRepository(catalogCalls, categoryCalls);
    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(repository),
        ],
        child: const MaterialApp(
          home: Scaffold(
            body: StorefrontCatalogScreen(
              initialCategoryId: '42010000-0000-4000-8000-000000000001',
              onFilterCategory: _ignoreCategoryNullable,
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(categoryCalls, ['42010000-0000-4000-8000-000000000001']);
    expect(catalogCalls, isEmpty);

    // Without an authored category the plain brand/page read stays.
    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(repository),
        ],
        child: const MaterialApp(
          home: Scaffold(body: StorefrontCatalogScreen()),
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(catalogCalls, [null]);
    expect(categoryCalls, ['42010000-0000-4000-8000-000000000001']);
  });
}

void _ignoreCategory(String id) {}
void _ignoreCategoryNullable(String? id) {}

class _FakeCatalogRepository extends StorefrontCatalogRepository {
  const _FakeCatalogRepository();

  @override
  Future<List<ShopCategoryOption>> shopCategoryOptions() async => const [];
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
        id: 'starter-hoodie',
        title: 'Starter hoodie',
        description: 'A storefront product card owned by the catalog package.',
        priceLabel: '24.00 USD',
        variantId: 'starter-hoodie-variant',
        badge: 'Featured',
      ),
    ];
  }

  @override
  Future<List<StorefrontCartLine>> cartLines() async {
    return const [
      StorefrontCartLine(
        lineId: 'line-starter-hoodie',
        productId: 'starter-hoodie',
        title: 'Starter hoodie',
        quantity: 1,
        priceLabel: '24.00 USD',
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

class _EmptyCatalogRepository extends StorefrontCatalogRepository {
  const _EmptyCatalogRepository();

  @override
  Future<List<ShopCategoryOption>> shopCategoryOptions() async => const [];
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
    return const <StorefrontProductSummary>[];
  }

  @override
  Future<List<StorefrontCartLine>> cartLines() async {
    return const <StorefrontCartLine>[];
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
    return const StorefrontCartWriteResult(
      cartId: 'cart-1',
      lines: <StorefrontCartLine>[],
    );
  }

  @override
  Future<StorefrontCartWriteResult> updateCartLine(
    StorefrontUpdateCartLineDraft draft,
  ) async {
    return const StorefrontCartWriteResult(
      cartId: 'cart-1',
      lines: <StorefrontCartLine>[],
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


class _DirectoryCatalogRepository extends StorefrontCatalogRepository {
  const _DirectoryCatalogRepository();

  @override
  Future<List<ShopCategoryOption>> shopCategoryOptions() async => const [];

  @override
  Future<List<StorefrontBrand>> brands() async => const [];

  @override
  Future<StorefrontBrandDetail?> brand(String slug) async => null;

  @override
  Future<StorefrontBrandDirectory?> brandDirectory({String search = ''}) async =>
      const StorefrontBrandDirectory(
        entries: [
          StorefrontBrandOption(id: 'brand-uuid', name: 'Acme'),
          StorefrontBrandOption(id: 'other-uuid', name: 'Globex'),
        ],
        hasMore: true,
      );

  @override
  Future<List<StorefrontProductSummary>> sameBrandProducts(
      {required String brandId, required String excludeProductId}) async => const [];

  @override
  Future<StorefrontCatalogPage> catalog({int page = 1, int perPage = 12, String? brandId}) async =>
      StorefrontCatalogPage(
        items: const [
          StorefrontProductSummary(id: 'p1', title: 'Filtered product', description: '', priceLabel: '10 USD'),
        ],
        page: page,
        perPage: perPage,
        total: 1,
        hasNext: false,
      );

  @override
  Future<StorefrontProductDetail?> product({String? id, String? handle}) async => null;

  @override
  Future<List<StorefrontProductSummary>> featuredProducts() async => const [];
}

class _EmptyDirectoryCatalogRepository extends StorefrontCatalogRepository {
  const _EmptyDirectoryCatalogRepository();

  @override
  Future<List<ShopCategoryOption>> shopCategoryOptions() async => const [];

  @override
  Future<List<StorefrontBrand>> brands() async => const [];

  @override
  Future<StorefrontBrandDetail?> brand(String slug) async => null;

  @override
  Future<StorefrontBrandDirectory?> brandDirectory({String search = ''}) async =>
      const StorefrontBrandDirectory(entries: [], hasMore: false);

  @override
  Future<List<StorefrontProductSummary>> sameBrandProducts(
      {required String brandId, required String excludeProductId}) async => const [];

  @override
  Future<StorefrontProductDetail?> product({String? id, String? handle}) async => null;

  @override
  Future<List<StorefrontProductSummary>> featuredProducts() async => const [];
}

class _FailingDirectoryCatalogRepository extends StorefrontCatalogRepository {
  const _FailingDirectoryCatalogRepository();

  @override
  Future<List<ShopCategoryOption>> shopCategoryOptions() async => const [];

  @override
  Future<List<StorefrontBrand>> brands() async => const [];

  @override
  Future<StorefrontBrandDetail?> brand(String slug) async => null;

  @override
  Future<StorefrontBrandDirectory?> brandDirectory({String search = ''}) async =>
      throw Exception('offline');

  @override
  Future<List<StorefrontProductSummary>> sameBrandProducts(
      {required String brandId, required String excludeProductId}) async => const [];

  @override
  Future<StorefrontProductDetail?> product({String? id, String? handle}) async => null;

  @override
  Future<List<StorefrontProductSummary>> featuredProducts() async => const [];
}

class _BrandProductRepository extends StorefrontCatalogRepository {
  const _BrandProductRepository();

  @override
  Future<List<ShopCategoryOption>> shopCategoryOptions() async => const [];

  @override
  Future<StorefrontProductDetail?> product({String? id, String? handle}) async =>
      StorefrontProductDetail(
        id: 'product-1',
        title: 'Branded product',
        description: null,
        variants: const [],
        brandId: 'brand-uuid',
        brandName: 'Acme',
      );

  @override
  Future<List<StorefrontProductSummary>> sameBrandProducts(
          {required String brandId, required String excludeProductId}) async =>
      const [
        StorefrontProductSummary(
            id: 'sibling-id', title: 'Sibling product', description: '', priceLabel: '10 USD'),
      ];

  @override
  Future<List<StorefrontBrand>> brands() async => const [];

  @override
  Future<StorefrontBrandDetail?> brand(String slug) async => null;

  @override
  Future<StorefrontBrandDirectory?> brandDirectory({String search = ''}) async => null;

  @override
  Future<List<StorefrontProductSummary>> featuredProducts() async => const [];

  @override
  Future<List<StorefrontCartLine>> cartLines() async => const [];

  @override
  Future<StorefrontCartWriteResult> createCart(StorefrontCreateCartDraft draft) async =>
      const StorefrontCartWriteResult(cartId: 'cart', lines: []);

  @override
  Future<StorefrontCartWriteResult> addCartLine(StorefrontAddCartLineDraft draft) async =>
      const StorefrontCartWriteResult(cartId: 'cart', lines: []);

  @override
  Future<StorefrontCartWriteResult> updateCartLine(StorefrontUpdateCartLineDraft draft) async =>
      const StorefrontCartWriteResult(cartId: 'cart', lines: []);

  @override
  Future<StorefrontCartWriteResult> removeCartLine(String lineId) async =>
      const StorefrontCartWriteResult(cartId: 'cart', lines: []);
}

class _FailingSameBrandProductRepository extends _BrandProductRepository {
  const _FailingSameBrandProductRepository();

  @override
  Future<List<StorefrontProductSummary>> sameBrandProducts(
          {required String brandId, required String excludeProductId}) async =>
      throw Exception('offline');
}

class _ShopDirectoryRepository extends _EmptyCatalogRepository {
  const _ShopDirectoryRepository(this.options);

  final List<ShopCategoryOption> options;

  @override
  Future<List<ShopCategoryOption>> shopCategoryOptions() async => options;
}

class _FailingShopRepository extends _EmptyCatalogRepository {
  const _FailingShopRepository();

  @override
  Future<List<ShopCategoryOption>> shopCategoryOptions() async =>
      throw Exception('offline');
}

class _CategoryRecordingRepository extends _EmptyCatalogRepository {
  _CategoryRecordingRepository(this.catalogCalls, this.categoryCalls);

  final List<String?> catalogCalls;
  final List<String?> categoryCalls;

  @override
  Future<StorefrontCatalogPage> catalog(
      {int page = 1, int perPage = 12, String? brandId}) async {
    catalogCalls.add(brandId);
    return StorefrontCatalogPage(
        items: const [], page: page, perPage: perPage, total: 0, hasNext: false);
  }

  @override
  Future<StorefrontCatalogPage> categoryCatalog(
      {int page = 1, int perPage = 12, String? brandId, String? categoryId}) async {
    categoryCalls.add(categoryId);
    return StorefrontCatalogPage(
        items: const [], page: page, perPage: perPage, total: 0, hasNext: false);
  }
}
