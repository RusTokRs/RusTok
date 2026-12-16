class StorefrontProductSummary {
  const StorefrontProductSummary({
    required this.id,
    required this.title,
    required this.description,
    required this.priceLabel,
    this.variantId,
    this.badge,
    this.handle,
  });

  final String id;
  final String title;
  final String description;
  final String priceLabel;
  final String? variantId;
  final String? badge;
  final String? handle;

  bool get canAddToCart => variantId != null && variantId!.trim().isNotEmpty;
}

class StorefrontCatalogPage {
  const StorefrontCatalogPage({required this.items, required this.page, required this.perPage,
    required this.total, required this.hasNext});
  final List<StorefrontProductSummary> items;
  final int page;
  final int perPage;
  final int total;
  final bool hasNext;
}

class StorefrontCartLine {
  const StorefrontCartLine({
    required this.lineId,
    required this.productId,
    required this.title,
    required this.quantity,
    required this.priceLabel,
  });

  final String lineId;
  final String productId;
  final String title;
  final int quantity;
  final String priceLabel;
}

class StorefrontCartSummary {
  const StorefrontCartSummary({
    required this.lines,
    required this.totalQuantity,
    required this.totalLabel,
    required this.canStartCheckout,
  });

  final List<StorefrontCartLine> lines;
  final int totalQuantity;
  final String totalLabel;
  final bool canStartCheckout;

  bool get isEmpty => lines.isEmpty;
}

class StorefrontProductVariant {
  const StorefrontProductVariant({required this.id, required this.title, this.sku,
    required this.inStock, required this.priceLabel});
  final String id;
  final String title;
  final String? sku;
  final bool inStock;
  final String priceLabel;
}

class StorefrontProductDetail {
  const StorefrontProductDetail({required this.id, required this.title, this.description,
    required this.variants, this.brandId, this.brandName});
  final String id;
  final String title;
  final String? description;
  final List<StorefrontProductVariant> variants;

  /// The web `admittedPrimaryBrand` result: exactly one valid primary link
  /// matched against the `primaryBrand` projection; both null otherwise.
  final String? brandId;
  final String? brandName;
}
