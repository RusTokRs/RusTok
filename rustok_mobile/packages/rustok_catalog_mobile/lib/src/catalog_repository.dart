import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'brands.dart';
import 'product_summary.dart';
import 'shop_categories.dart';

abstract class StorefrontCatalogRepository {
  const StorefrontCatalogRepository();
  Future<List<StorefrontProductSummary>> featuredProducts();

  /// Hosts using the canonical Product catalog override this method. Legacy
  /// repositories can expose their featured list; pagination is local there.
  Future<StorefrontCatalogPage> catalog({int page = 1, int perPage = 12, String? brandId}) async {
    // The legacy featured-list fallback has no brand membership to scope by.
    if (brandId != null) throw const FormatException('Brand products are unavailable');
    if (page < 1 || perPage < 1 || perPage > 48) throw const FormatException('Catalog page is invalid');
    final items = await featuredProducts();
    final lastPage = items.isEmpty ? 1 : ((items.length - 1) ~/ perPage) + 1;
    if (page > lastPage) return StorefrontCatalogPage(items: const [], page: page, perPage: perPage,
      total: items.length, hasNext: false);
    final start = (page - 1) * perPage;
    final end = start + perPage > items.length ? items.length : start + perPage;
    return StorefrontCatalogPage(items: items.sublist(start, end), page: page, perPage: perPage,
      total: items.length, hasNext: end < items.length);
  }

  /// Category-scoped catalog page (web's `/products?category_id=`): the
  /// authored category travels inside the catalog filter. The frozen
  /// [catalog] signature stays the brand/page boundary; hosts override
  /// this method for the filter read, legacy repositories reject a
  /// non-empty category instead of silently dropping it.
  Future<StorefrontCatalogPage> categoryCatalog({int page = 1, int perPage = 12, String? brandId, String? categoryId}) async {
    if (categoryId != null && categoryId.trim().isNotEmpty) {
      throw const FormatException('Category products are unavailable');
    }
    return catalog(page: page, perPage: perPage, brandId: brandId);
  }

  /// The shop preview category directory (web's
  /// `STOREFRONT_SHOP_CATEGORIES_QUERY`, `shopPreview: true`); a failed
  /// read throws and is distinct from an empty list, which hides the
  /// category entrances.
  Future<List<ShopCategoryOption>> shopCategoryOptions();

  Future<StorefrontProductDetail?> product({String? id, String? handle});

  /// The active brand directory (web's `STOREFRONT_BRANDS_QUERY`, capped at
  /// 100 entries); a failed read throws and is distinct from an empty list.
  Future<List<StorefrontBrand>> brands();

  /// One brand by slug: `null` when absent or inactive
  /// (`brand?.isActive ? brand : null` on web), throw on a failed read.
  Future<StorefrontBrandDetail?> brand(String slug);

  /// The web `SameBrandProductsSection` rail: one brand-scoped page
  /// (1 x 9) filtered client-side to active published rows, excluding
  /// [excludeProductId] and capped at 8; a failed read throws and the
  /// screen hides the rail.
  Future<List<StorefrontProductSummary>> sameBrandProducts(
      {required String brandId, required String excludeProductId});

  /// The optional catalog brand directory for [search]; `null` hides the
  /// section (disabled module), a failed read throws and the screen hides
  /// it too — mirroring web's `.catch(() => null)`.
  Future<StorefrontBrandDirectory?> brandDirectory({String search = ''});

  Future<List<StorefrontCartLine>> cartLines();

  Future<StorefrontCartSummary> cartSummary() async {
    final lines = await cartLines();
    return StorefrontCartSummary(
      lines: lines,
      totalQuantity: lines.fold<int>(0, (sum, line) => sum + line.quantity),
      totalLabel: _cartSummaryTotalLabel(lines),
      canStartCheckout: lines.isNotEmpty,
    );
  }

  Future<StorefrontCartWriteResult> createCart(StorefrontCreateCartDraft draft);

  Future<StorefrontCartWriteResult> addCartLine(StorefrontAddCartLineDraft draft);

  Future<StorefrontCartWriteResult> updateCartLine(
    StorefrontUpdateCartLineDraft draft,
  );

  Future<StorefrontCartWriteResult> removeCartLine(String lineId);
}

final storefrontCatalogRepositoryProvider =
    Provider<StorefrontCatalogRepository>((ref) {
  throw UnimplementedError(
    'The host must override storefrontCatalogRepositoryProvider with the module GraphQL repository or a test double.',
  );
});

final featuredProductsProvider =
    FutureProvider<List<StorefrontProductSummary>>((ref) {
  return ref.watch(storefrontCatalogRepositoryProvider).featuredProducts();
});

final cartLinesProvider = FutureProvider<List<StorefrontCartLine>>((ref) {
  return ref.watch(storefrontCatalogRepositoryProvider).cartLines();
});

final cartSummaryProvider = FutureProvider<StorefrontCartSummary>((ref) {
  return ref.watch(storefrontCatalogRepositoryProvider).cartSummary();
});

String _cartSummaryTotalLabel(List<StorefrontCartLine> lines) {
  final nonEmptyPrices = lines
      .map((line) => line.priceLabel.trim())
      .where((label) => label.isNotEmpty)
      .toList(growable: false);
  if (nonEmptyPrices.isEmpty) {
    return 'Calculated at checkout';
  }
  if (nonEmptyPrices.length == 1) {
    return nonEmptyPrices.single;
  }
  return 'Line totals shown below';
}

class StorefrontCreateCartDraft {
  const StorefrontCreateCartDraft({
    this.email,
    this.currencyCode,
    this.countryCode,
    this.locale,
  });

  final String? email;
  final String? currencyCode;
  final String? countryCode;
  final String? locale;
}

class StorefrontAddCartLineDraft {
  const StorefrontAddCartLineDraft({
    required this.variantId,
    this.quantity = 1,
  });

  final String variantId;
  final int quantity;
}

class StorefrontUpdateCartLineDraft {
  const StorefrontUpdateCartLineDraft({
    required this.lineId,
    required this.quantity,
  });

  final String lineId;
  final int quantity;
}

class StorefrontCartWriteResult {
  const StorefrontCartWriteResult({
    required this.cartId,
    required this.lines,
  });

  final String cartId;
  final List<StorefrontCartLine> lines;
}
