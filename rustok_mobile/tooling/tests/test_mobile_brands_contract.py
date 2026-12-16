"""Owner, Next and mobile contract for the storefront brand directory."""

from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]

OWNER = "crates/modules/rustok-commerce/src/graphql/product_catalog.rs"
TYPES = "crates/modules/rustok-commerce/src/graphql/types.rs"
BRAND_MEDIA = "crates/modules/rustok-commerce/src/graphql/brand_media.rs"
NEXT_LIST = "apps/next-frontend/src/app/[locale]/brands/page.tsx"
NEXT_DETAIL = "apps/next-frontend/src/app/[locale]/brands/[slug]/page.tsx"
NEXT_FTL = "apps/next-frontend/messages/en.ftl"
PACKAGE = "rustok_mobile/packages/rustok_catalog_mobile/lib/src/"
HOST = "rustok_mobile/apps/rustok_frontend_mobile/lib/data/storefront_catalog_repository.dart"
ROUTER = "rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart"


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


def test_owner_brand_queries_are_module_gated_and_tenant_scoped() -> None:
    owner = read(OWNER)
    # The brand module gate runs before every storefront brand read.
    assert owner.count('require_module_enabled(ctx, "brand")') >= 3
    assert "async fn brand_by_slug(" in owner
    assert "Err(rustok_brand::BrandError::SlugNotFound(_)) => Ok(None)" in owner
    assert 'Error::new("Brand could not be loaded")' in owner
    assert "async fn brands(" in owner
    assert "per_page.unwrap_or(20)" in owner
    # The brand-scoped catalog takes the exact membership id as a top-level
    # argument, mirroring web's `brandId` variable.
    assert "async fn storefront_product_catalog(" in owner
    assert "brand_id: Option<Uuid>" in owner

    types = read(TYPES)
    list_start = types.index("pub struct GqlBrandListResponse")
    list_block = types[list_start : types.index("}", list_start)]
    for field in ("pub items: Vec<GqlBrand>", "pub total: u64", "pub page: u64", "pub per_page: u64"):
        assert field in list_block, field
    filter_start = types.index("pub struct GqlBrandFilter")
    filter_block = types[filter_start : types.index("}", filter_start)]
    assert "pub is_active: Option<bool>" in filter_block
    assert "pub category_id: Option<Uuid>" in filter_block
    brand_start = types.index("pub struct GqlBrand {")
    brand_block = types[brand_start : types.index("}", brand_start)]
    assert "pub website_url: Option<String>" in brand_block
    assert "pub is_active: bool" in brand_block

    media = read(BRAND_MEDIA)
    assert "async fn logo_image(" in media


def test_next_brand_pages_separate_failure_empty_and_inactive_states() -> None:
    listing = read(NEXT_LIST)
    assert "const STOREFRONT_BRANDS_QUERY" in listing
    assert "brands(filter: { isActive: true, categoryId: $categoryId }, locale: $locale, perPage: 100)" in listing
    for field in ("id", "slug", "name", "description", "websiteUrl", "logoImage { url }"):
        assert field in listing, field
    # Failure (null) is distinct from a successful empty directory.
    assert "// Render a read failure separately from a successful empty directory." in listing
    assert "brands === null ?" in listing
    assert "brands.length === 0 ?" in listing
    for copy in (
        "'Brand Directory'",
        "'All official brands, manufacturers, and collaboration partners available across our catalog.'",
        "'The brand directory is temporarily unavailable.'",
        "'No brands found'",
        "'There are no registered brands matching the selection.'",
        "'View products'",
    ):
        assert copy in listing, copy

    detail = read(NEXT_DETAIL)
    assert "const BRAND_BY_SLUG_QUERY" in detail
    assert "brandBySlug(slug: $slug, locale: $locale)" in detail
    assert "Brand could not be loaded" in detail
    # Inactive brands read as absence, not as a detail page.
    assert "brand?.isActive ? brand : null" in detail
    for copy in ("'Official Brand'", "'Official Website'", "'Brand Products'", "'Home'", "'Brands'"):
        assert copy in detail, copy
    # A failed products read keeps the brand visible instead of an empty grid.
    assert "// Keep brand details visible; a failed read does not establish an empty catalog." in detail
    assert "perPage: 24" in detail
    assert "catalogText('unavailable')" in detail
    ftl = read(NEXT_FTL)
    assert "Catalog-unavailable = The catalog is temporarily unavailable. Try again later." in ftl


def test_mobile_brand_surface_mounts_directory_detail_and_products() -> None:
    models = read(PACKAGE + "brands.dart")
    for marker in ("class StorefrontBrand {", "class StorefrontBrandDetail {"):
        assert marker in models, f"brand models missing `{marker}`"
    repository = read(PACKAGE + "catalog_repository.dart")
    for marker in (
        "Future<List<StorefrontBrand>> brands();",
        "Future<StorefrontBrandDetail?> brand(String slug);",
        "Future<StorefrontCatalogPage> catalog({int page = 1, int perPage = 12, String? brandId})",
    ):
        assert marker in repository, f"catalog repository missing `{marker}`"

    host = read(HOST)
    for marker in (
        "query StorefrontMobileBrands",
        "brands(filter: { isActive: true }, locale: $locale, perPage: 100)",
        "query StorefrontMobileBrand($slug: String!, $locale: String)",
        "brandBySlug(slug: $slug, locale: $locale)",
        "$brandId: UUID",
        "brandId: $brandId",
        "Brand could not be loaded",
        "if (!isActive) return null;",
    ):
        assert marker in host, f"host repository missing `{marker}`"

    screens = read(PACKAGE + "catalog_screens.dart")
    for copy in (
        "class BrandsScreen",
        "class BrandScreen",
        "'Brand Directory'",
        "'All official brands, manufacturers, and collaboration partners available across our catalog.'",
        "'The brand directory is temporarily unavailable.'",
        "'No brands found'",
        "'There are no registered brands matching the selection.'",
        "'View products'",
        "'Official Brand'",
        "'Official Website'",
        "'Brand Products'",
        "'The catalog is temporarily unavailable. Try again later.'",
        "'Brand not found'",
        "catalog(page:",
        "brandId:",
    ):
        assert copy in screens, f"catalog screens missing `{copy}`"

    router = read(ROUTER)
    for marker in (
        "const brandsPath = '/brands';",
        "GoRoute(path: brandsPath,",
        "GoRoute(path: '$brandsPath/:slug',",
        "_SurfaceLinkCard(title: 'Brands'",
    ):
        assert marker in router, f"router missing `{marker}`"
