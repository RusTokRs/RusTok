"""Owner, Next and mobile contract for the product brand line and same-brand rail."""

from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]

OWNER = "crates/modules/rustok-commerce/src/graphql/product_catalog.rs"
NEXT_PRODUCTS = "apps/next-frontend/packages/rustok-product/src/api/products.ts"
NEXT_VIEW = "apps/next-frontend/packages/rustok-product/src/components/product-detail-view.tsx"
NEXT_RAIL = "apps/next-frontend/packages/rustok-product/src/components/same-brand-products-section.tsx"
NEXT_FTL = "apps/next-frontend/messages/en.ftl"
PACKAGE = "rustok_mobile/packages/rustok_catalog_mobile/lib/src/"
HOST = "rustok_mobile/apps/rustok_frontend_mobile/lib/data/storefront_catalog_repository.dart"
ROUTER = "rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart"


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


def test_owner_exposes_primary_brand_and_brand_membership() -> None:
    owner = read(OWNER)
    assert "async fn product_brand(" in owner
    assert "find(|link| link.is_primary)" in owner
    assert "async fn product_brands(" in owner
    assert "read_product_brand_links" in owner


def test_next_product_detail_admits_exactly_one_valid_primary_brand() -> None:
    products = read(NEXT_PRODUCTS)
    assert "query StorefrontCommerceProduct($locale: String, $id: UUID, $handle: String, $includePrimaryBrand: Boolean!)" in products
    assert "brands { brandId isPrimary }" in products
    assert "primaryBrand @include(if: $includePrimaryBrand) { id name }" in products

    view = read(NEXT_VIEW)
    assert "function admittedPrimaryBrand(" in view
    # Exactly one primary link, canonical non-nil lowercase UUID, exact id
    # match against the primaryBrand projection and a non-empty trimmed name.
    assert "primary.length !== 1" in view
    assert 'brandId.length !== 36' in view
    assert 'brandId === "00000000-0000-0000-0000-000000000000"' in view
    assert r"/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/" in view
    assert "brand?.id !== brandId" in view
    assert 'typeof brand.name !== "string"' in view
    assert "name ? { id: brandId, name } : null" in view
    assert 't("primaryBrandLabel")' in view
    assert "new URLSearchParams({ brand_id: primaryBrand.id })" in view

    ftl = read(NEXT_FTL)
    assert "Product-primaryBrandLabel = Brand:" in ftl
    assert "Product-sameBrandProducts = Same brand" in ftl


def test_next_same_brand_rail_is_optional_and_filters_rows_client_side() -> None:
    rail = read(NEXT_RAIL)
    assert "primary.length !== 1" in rail
    assert "const currentId = parsePricingUuid(product.id);" in rail
    assert "const brandId = parsePricingUuid(primary[0].brandId);" in rail
    assert "{ page: 1, perPage: 9 }" in rail
    assert 'item?.status?.toLowerCase() !== "active"' in rail
    assert "typeof item.publishedAt !== \"string\"" in rail
    assert "!item.publishedAt.trim()" in rail
    assert "const seen = new Set([currentId]);" in rail
    assert "if (cards.length === 8) break;" in rail
    assert "// Optional merchandising must not block the primary Product or its buyer." in rail
    assert "if (cards.length === 0) return null;" in rail


def test_mobile_product_transports_the_admitted_brand_and_the_rail() -> None:
    models = read(PACKAGE + "product_summary.dart")
    assert "class StorefrontProductDetail {" in models
    assert "final String? brandId;" in models
    assert "final String? brandName;" in models

    repository = read(PACKAGE + "catalog_repository.dart")
    assert (
        "Future<List<StorefrontProductSummary>> sameBrandProducts(\n"
        "      {required String brandId, required String excludeProductId});"
    ) in repository

    host = read(HOST)
    for marker in (
        "brands { brandId isPrimary }",
        "primaryBrand { id name }",
        "primary.length != 1",
        'brandId == \'00000000-0000-0000-0000-000000000000\'',
        "brand['id'] != brandId",
        "Future<List<StorefrontProductSummary>> sameBrandProducts(",
        "status.toLowerCase() != 'active'",
        "publishedAt",
        "cards.length == 8",
        "excludeProductId",
    ):
        assert marker in host, f"host repository missing `{marker}`"

    screens = read(PACKAGE + "catalog_screens.dart")
    for marker in (
        "class _SameBrandRail",
        "'Same brand'",
        "sameBrandProducts(",
        "widget.onOpenBrand?.call(",
        "'Brand:'",
        "onOpenBrand",
        "onOpenProduct",
    ):
        assert marker in screens, f"catalog screens missing `{marker}`"

    router = read(ROUTER)
    for marker in (
        "onOpenBrand: (brandId) => context.go('$productsPath?brand_id=$brandId')",
        "onOpenProduct: (product) => context.go(storefrontProductPath(product))",
    ):
        assert marker in router, f"router missing `{marker}`"
