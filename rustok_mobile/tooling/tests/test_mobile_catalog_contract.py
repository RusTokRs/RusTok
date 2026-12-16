"""Source-backed contracts for the mobile Product catalog and detail boundaries."""

from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


PACKAGE = "rustok_mobile/packages/rustok_catalog_mobile/lib/src/"
HOST = "rustok_mobile/apps/rustok_frontend_mobile/lib/data/storefront_catalog_repository.dart"
OWNER = "crates/modules/rustok-commerce/src/graphql/product_catalog.rs"
PRODUCT = "crates/modules/rustok-product/src/services/catalog/queries.rs"


def test_catalog_page_uses_product_owner_and_validates_echoed_scope():
    host = read(HOST)
    owner = read(OWNER)
    product = read(PRODUCT)
    types = read("crates/modules/rustok-commerce/src/graphql/types.rs")
    assert "pub struct GqlProductListItem" in types
    assert "pub price_from: Option<GqlProductListPrice>" in types
    assert "pub compare_at_amount: Option<String>" in types
    assert "pub on_sale: bool" in types
    assert "storefrontProductCatalog(locale: $locale, filter: $filter, brandId: $brandId)" in host
    assert "total page perPage hasNext" in host
    assert "priceFrom { currencyCode amount compareAtAmount onSale }" in host
    assert "async fn storefront_product_catalog" in owner
    assert "pub struct StorefrontProductCatalogFilter" in owner
    assert "let per_page = filter.per_page.unwrap_or(12)" in owner
    assert "page == 0 || per_page == 0 || per_page > 48" in product
    assert "receivedPage is! int || receivedPage != page" in host
    assert "receivedPerPage is! int || receivedPerPage != perPage" in host
    assert "(hasNext && items.isEmpty)" in host
    assert "sortBy': 'published_at', 'sortDirection': 'desc'" in host


def test_catalog_pagination_preserves_failed_page_and_refresh_snapshot():
    screens = read(PACKAGE + "catalog_screens.dart")
    repository = read(PACKAGE + "catalog_repository.dart")
    assert "Future<StorefrontCatalogPage> catalog({int page = 1, int perPage = 12, String? brandId})" in repository
    assert "final requested = _page;" in screens
    assert "repository.catalog(page: requested, brandId: widget.initialBrandId)" in screens
    assert "if (requested == 1) { _items.clear(); _seen.clear(); }" in screens
    assert "if (_hasNext) _page = page.page + 1;" in screens
    assert "if (refresh) { _page = 1; _hasNext = false; }" in screens
    assert "_seen.add(item.id.toLowerCase())" in screens
    assert "if (_error != null) _StorefrontErrorView" in screens
    assert "if (_loaded && !_loading && _error == null && _items.isEmpty)" in screens
    assert "product.canAddToCart ? () => _addToCart(product)" in screens
    assert "widget.onOpen!(product)" in screens


def test_product_detail_guards_stale_work_and_distinguishes_missing_variants():
    screens = read(PACKAGE + "catalog_screens.dart")
    assert "Future<StorefrontProductDetail?>.sync" in screens
    assert "generation == _generation" in screens
    assert "if (mounted) {\n        ref.invalidate(cartLinesProvider); ref.invalidate(cartSummaryProvider);" in screens
    assert "No variants are available." in screens
    assert "All variants are unavailable." in screens
    assert "Product not found" in screens
    assert "Product is unavailable" in screens
    assert "variant.id.trim().isEmpty ? null : () => _add(variant.id)" in screens
