"""Owner, Next and mobile contract for the optional catalog brand directory."""

from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]

OWNER = "crates/modules/rustok-commerce/src/graphql/product_catalog.rs"
NEXT_DIRECTORY = "apps/next-frontend/packages/rustok-product/src/api/brand-directory.ts"
NEXT_SEARCH = "apps/next-frontend/packages/rustok-product/src/catalog/brand-directory-search.ts"
NEXT_PAGE = "apps/next-frontend/src/app/[locale]/products/page.tsx"
NEXT_FORM = "apps/next-frontend/packages/rustok-product/src/components/catalog-brand-search.tsx"
NEXT_GRID = "apps/next-frontend/packages/rustok-product/src/components/product-grid.tsx"
NEXT_FTL = "apps/next-frontend/messages/en.ftl"
PACKAGE = "rustok_mobile/packages/rustok_catalog_mobile/lib/src/"
HOST = "rustok_mobile/apps/rustok_frontend_mobile/lib/data/storefront_catalog_repository.dart"
ROUTER = "rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart"


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


def test_owner_brand_directory_is_optional_and_does_not_touch_filters() -> None:
    owner = read(OWNER)
    assert "The optional Brand directory does not change the Product list's filters." in owner
    assert "async fn storefront_catalog_brands(" in owner
    assert "struct GqlStorefrontCatalogBrandDirectory" in owner
    assert "struct GqlStorefrontCatalogBrandOption" in owner
    # A disabled brand module is absence (section hidden), not an error.
    assert "MODULE_NOT_ENABLED" in owner
    assert "return Ok(None);" in owner
    assert '"Invalid Brand directory search"' in owner
    assert '"Brand directory is unavailable"' in owner
    assert '"Brand directory read exceeded its request budget"' in owner
    assert "BrandReadPort::storefront_directory" in owner


def test_next_directory_separates_hidden_invalid_and_filtered_states() -> None:
    directory = read(NEXT_DIRECTORY)
    assert "query StorefrontCatalogBrands($locale: String, $search: String)" in directory
    assert "storefrontCatalogBrands(locale: $locale, search: $search) { entries { id name } hasMore }" in directory
    assert 'throw new Error("Brand directory unavailable")' in directory
    # null (module disabled) and a failed read both hide the section.
    assert "if (directory === null) return null;" in directory
    assert "directory.entries.length > 24" in directory
    assert 'typeof directory.hasMore !== "boolean"' in directory
    assert 'throw new Error("Invalid Brand directory")' in directory
    # Entry admission: canonical UUID ids, trimmed non-empty names, and a
    # duplicate id cancels the entry (web's null-overwrite semantics).
    assert "parseCatalogBrandId(entry?.id)" in directory
    assert "rows.set(id, name && !rows.has(id) ? { id, name } : null);" in directory

    search = read(NEXT_SEARCH)
    assert "export const BRAND_DIRECTORY_SEARCH_LIMIT = 128;" in search
    assert "/[\\u0000-\\u001f\\u007f]/.test(search)" in search

    page = read(NEXT_PAGE)
    assert "if (query.brand_id !== undefined && !brandId) notFound();" in page
    assert "parseBrandDirectorySearch(query.brand_search)" in page

    form = read(NEXT_FORM)
    assert "maxLength={BRAND_DIRECTORY_SEARCH_LIMIT}" in form
    assert 'params.set("brand_search", value)' in form
    assert 'params.delete("brand_search")' in form

    grid = read(NEXT_GRID)
    assert 't("activeBrandFilter")' in grid
    assert 'aria-label={t("removeBrandFilter")}' in grid

    ftl = read(NEXT_FTL)
    for line in (
        "Catalog-brandDirectoryTitle = Brands",
        "Catalog-brandDirectorySearch = Find brands",
        "Catalog-brandDirectoryEmpty = No matching brands.",
        "Catalog-brandDirectoryMore = More brands are available. Narrow your search to see them.",
        "Catalog-activeBrandFilter = Brand filter",
        "Catalog-removeBrandFilter = Remove brand filter",
    ):
        assert line in ftl, line


def test_mobile_brand_directory_hides_on_failure_and_filters_the_catalog() -> None:
    models = read(PACKAGE + "brands.dart")
    for marker in (
        "const BRAND_DIRECTORY_SEARCH_LIMIT = 128;",
        "String? parseStorefrontBrandId(",
        "String parseStorefrontBrandSearch(",
        "class StorefrontBrandOption {",
        "class StorefrontBrandDirectory {",
    ):
        assert marker in models, f"brand models missing `{marker}`"

    repository = read(PACKAGE + "catalog_repository.dart")
    assert "Future<StorefrontBrandDirectory?> brandDirectory({String search = ''});" in repository

    host = read(HOST)
    for marker in (
        "query StorefrontMobileCatalogBrands($locale: String, $search: String)",
        "storefrontCatalogBrands(locale: $locale, search: $search) { entries { id name } hasMore }",
        "if (payload == null) return null;",
        "entries.length > 24",
        "Brand directory is invalid",
        "rows[id] = (name.isNotEmpty && !rows.containsKey(id))",
        "'search': search.isEmpty ? null : search",
    ):
        assert marker in host, f"host repository missing `{marker}`"

    screens = read(PACKAGE + "catalog_screens.dart")
    for marker in (
        "initialBrandId",
        "initialBrandSearch",
        "onFilterBrand",
        "onBrandSearch",
        "brandDirectory(",
        "'Brands'",
        "'Find brands'",
        "'No matching brands.'",
        "'More brands are available. Narrow your search to see them.'",
        "'Brand filter'",
        "'Remove brand filter'",
        "didUpdateWidget",
        "widget.onFilterBrand?.call(null)",
        "widget.onFilterBrand?.call(",
    ):
        assert marker in screens, f"catalog screens missing `{marker}`"

    router = read(ROUTER)
    for marker in (
        "parseStorefrontBrandId(rawBrandId)",
        "initialBrandId: brandId",
        "initialBrandSearch: parseStorefrontBrandSearch(",
        "'Page not found'",
        "params.remove('page')",
        "params['brand_id'] = nextBrandId",
        "params.remove('brand_id')",
        "params['brand_search'] = search",
        "params.remove('brand_search')",
    ):
        assert marker in router, f"router missing `{marker}`"
