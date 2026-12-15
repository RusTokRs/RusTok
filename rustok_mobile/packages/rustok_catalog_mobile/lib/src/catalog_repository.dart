import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'product_summary.dart';

abstract class StorefrontCatalogRepository {
  const StorefrontCatalogRepository();
  Future<List<StorefrontProductSummary>> featuredProducts();

  /// Hosts using the canonical Product catalog override this method. Legacy
  /// repositories can expose their featured list; pagination is local there.
  Future<StorefrontCatalogPage> catalog({int page = 1, int perPage = 12}) async {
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

  Future<StorefrontProductDetail?> product({String? id, String? handle});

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
    'Host app must override storefrontCatalogRepositoryProvider with a host-owned repository.',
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
