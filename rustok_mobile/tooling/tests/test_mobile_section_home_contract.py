"""Owner, Next and mobile contract for the Shop section-home landing (`/shop`)."""

from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]

OWNER_QUERY = "crates/modules/rustok-pages/src/graphql/query.rs"
NEXT_PAGE_QUERY = "apps/next-frontend/packages/rustok-pages/src/api/page-query.ts"
NEXT_DECORATION = (
    "apps/next-frontend/packages/rustok-pages/src/components/"
    "published-section-home.tsx"
)
NEXT_SLOTS = (
    "apps/next-frontend/packages/rustok-pages/src/components/shop-catalog-slots.ts"
)
NEXT_SLOT_PLAN = (
    "apps/next-frontend/packages/rustok-pages/src/components/"
    "shop-catalog-marker-plan.ts"
)
NEXT_RENDER_SHOP = "apps/next-frontend/src/features/shop/render-shop.tsx"
NEXT_SHOP_ROUTES = "apps/next-frontend/src/features/shop/routes.ts"
NEXT_SHOP_LANDING = (
    "apps/next-frontend/packages/rustok-product/src/components/shop-landing.tsx"
)
NEXT_SHOP_CATALOG = (
    "apps/next-frontend/packages/rustok-product/src/components/shop-catalog.tsx"
)
NEXT_PRODUCTS_API = "apps/next-frontend/packages/rustok-product/src/api/products.ts"
NEXT_SHOP_CATEGORIES = (
    "apps/next-frontend/packages/rustok-product/src/catalog/shop-categories.ts"
)
NEXT_PAGINATION = (
    "apps/next-frontend/packages/rustok-product/src/catalog/pagination.ts"
)
NEXT_FTL = "apps/next-frontend/messages/en.ftl"

PAGES_REPOSITORY = "rustok_mobile/packages/rustok_pages_mobile/lib/src/repository.dart"
PAGES_SLOTS = "rustok_mobile/packages/rustok_pages_mobile/lib/src/section_home_slots.dart"
PAGES_RENDERER = "rustok_mobile/packages/rustok_pages_mobile/lib/src/renderer.dart"
PAGES_SCREENS = "rustok_mobile/packages/rustok_pages_mobile/lib/src/screens.dart"
PAGES_EXPORT = "rustok_mobile/packages/rustok_pages_mobile/lib/rustok_pages_mobile.dart"
CATALOG_REPOSITORY = (
    "rustok_mobile/packages/rustok_catalog_mobile/lib/src/catalog_repository.dart"
)
CATALOG_SCREENS = "rustok_mobile/packages/rustok_catalog_mobile/lib/src/catalog_screens.dart"
CATALOG_SHOP = (
    "rustok_mobile/packages/rustok_catalog_mobile/lib/src/shop_categories.dart"
)
HOST = "rustok_mobile/apps/rustok_frontend_mobile/lib/data/storefront_catalog_repository.dart"
ROUTER = "rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart"


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


def test_owner_section_home_is_released_module_content() -> None:
    query = read(OWNER_QUERY)
    assert "async fn storefront_section_home(" in query
    assert (
        "/// Released content assigned to a module's own section homepage, "
        "not to the site root." in query
    )
    assert "section: GqlStorefrontSection," in query
    # The Shop section requires both its owner module and Product content.
    assert 'let modules = [owner_slug, "product"];' in query
    assert "if section == crate::StorefrontSection::Shop" in query
    assert ".storefront_section_home_with_cache(" in query


def test_next_section_home_transport_is_optional_and_validated() -> None:
    page_query = read(NEXT_PAGE_QUERY)
    assert "export const STOREFRONT_SECTION_HOME_QUERY" in page_query
    assert (
        "query StorefrontSectionHome($section: StorefrontSection!, $locale: String)"
        in page_query
    )
    assert (
        "storefrontSectionHome(section: $section, locale: $locale) "
        "{ locale html css artifactHash }" in page_query
    )
    reader_start = page_query.index("export function readStorefrontSectionHome")
    reader_end = page_query.index("return landing;", reader_start)
    reader = page_query[reader_start:reader_end]
    assert 'throw new Error("Published section home query failed")' in reader
    assert "if (landing === null) return null;" in reader
    assert "assertPublishedLanding(landing);" in reader
    assert 'throw new Error("Invalid published landing")' in page_query


def test_next_shop_landing_composes_decoration_fallback_and_unavailable() -> None:
    decoration = read(NEXT_DECORATION)
    # Module gates precede the read: missing pages → fallback, read failure →
    # unavailable, an empty landing → fallback.
    assert 'SHOP: ["commerce", "product"],' in decoration
    assert 'if (!enabled.includes("pages")) return fallback;' in decoration
    assert "fetchPublishedSectionHome(section, locale, tenantSlug)" in decoration
    assert "if (!landing?.html.trim()) return fallback;" in decoration
    assert "return unavailable;" in decoration

    render_shop = read(NEXT_RENDER_SHOP)
    assert "<PublishedSectionHome" in render_shop
    assert 'section="SHOP"' in render_shop
    assert "fallback={<ShopCatalog {...catalog} />}" in render_shop
    assert "<ShopOverviewUnavailable locale={locale} retryHref={publicHref} />" in render_shop
    assert "<ShopLanding" in render_shop
    assert "decoration={" in render_shop

    routes = read(NEXT_SHOP_ROUTES)
    assert 'export const DEFAULT_SHOP_SEGMENT = "shop";' in routes

    landing = read(NEXT_SHOP_LANDING)
    assert 'catalog("shopTitle")' in landing
    assert 'catalog("subtitle")' in landing
    assert 'catalog("searchPlaceholder")' in landing
    assert 'catalog("searchSubmit")' in landing
    assert 'storefront("primaryCta")' in landing
    assert "action={catalogHref}" in landing

    catalog = read(NEXT_SHOP_CATALOG)
    assert "const SHOP_LIMIT = 8;" in catalog
    assert 't("shopPublicationUnavailable")' in catalog
    assert 't("shopRetry")' in catalog
    assert 't("shopBrowseCategories")' in catalog
    assert 't("shopCategoriesUnavailable")' in catalog
    assert 't("recentlyPublished")' in catalog
    assert 't("shopEmpty")' in catalog
    assert 't("unavailable")' in catalog
    assert 't("viewAll")' in catalog
    assert 't("shopOpenCategory", { category: categoryLink.label })' in catalog


def test_next_shop_slots_categories_and_copy_are_owner_bound() -> None:
    slots = read(NEXT_SLOTS)
    assert 'SHOP_CATALOG_ATTRIBUTE = "data-rustok-shop-catalog"' in slots
    assert 'SHOP_CATALOG_CATEGORY_ATTRIBUTE = "data-rustok-shop-category"' in slots
    assert 'combined: "v1"' in slots
    assert 'categories: "categories-v1"' in slots
    assert 'marker: "new-products-4-v1", count: 4' in slots
    assert 'marker: "new-products-v1", count: 8' in slots
    assert 'marker: "new-products-12-v1", count: 12' in slots
    # An arrival category must be a canonical non-nil lowercase UUID.
    assert 'if (category.length !== 36' in slots
    assert 'category === "00000000-0000-0000-0000-000000000000"' in slots
    assert r"/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(category)" in slots

    plan = read(NEXT_SLOT_PLAN)
    # Page-builder roots never leak their own markers into the plan.
    assert 'attribute("data-fly-page-body")' in plan
    assert 'attribute("data-rustok-page-builder-storefront")' in plan

    products_api = read(NEXT_PRODUCTS_API)
    assert "query StorefrontShopCategories($locale: String!)" in products_api
    assert "storefrontCatalogSearchOptions(locale: $locale, shopPreview: true)" in products_api
    assert "categoryOptions { value label name parentId imageUrl }" in products_api

    categories = read(NEXT_SHOP_CATEGORIES)
    assert "const ROOT_LIMIT = 8;" in categories
    assert "const CHILD_LIMIT = 3;" in categories
    assert "new URLSearchParams({ category_id: id })" in categories

    pagination = read(NEXT_PAGINATION)
    assert 'sortBy: "published_at"' in pagination
    assert 'sortDirection: "desc"' in pagination
    assert "sort_by: sortBy" in pagination

    ftl = read(NEXT_FTL)
    for line in (
        "Catalog-shopTitle = Shop",
        "Catalog-subtitle = Explore our collection of products, variants, and curated bundles",
        "Catalog-shopBrowseCategories = Shop by category",
        "Catalog-shopOpenCategory = Category: { $category }",
        "Catalog-shopCategoriesUnavailable = Categories are temporarily unavailable.",
        "Catalog-shopEmpty = No products have been published for this shop yet.",
        "Catalog-shopPublicationUnavailable = The published Shop page could not be loaded.",
        "Catalog-shopRetry = Try again",
        "Catalog-searchPlaceholder = Search products in catalog...",
        "Catalog-searchSubmit = Search catalog",
        "Catalog-unavailable = The catalog is temporarily unavailable. Try again later.",
        "Catalog-recentlyPublished = Recently published products",
        "Catalog-viewAll = View all products",
        "Storefront-primaryCta = Browse catalog",
    ):
        assert line in ftl, f"en.ftl missing `{line}`"


def test_mobile_section_home_and_shop_fallback_follow_the_contract() -> None:
    repository = read(PAGES_REPOSITORY)
    for marker in (
        "const storefrontSectionHomeQuery = r'''",
        "query MobileStorefrontSectionHome($section: StorefrontSection!, $locale: String)",
        "storefrontSectionHome(section: $section, locale: $locale) "
        "{ locale html css artifactHash }",
        "'Published section home query failed'",
        "Future<PublishedLanding?> sectionHome(",
    ):
        assert marker in repository, f"pages repository missing `{marker}`"

    slots = read(PAGES_SLOTS)
    for marker in (
        "SHOP_CATALOG_ATTRIBUTE = 'data-rustok-shop-catalog'",
        "SHOP_CATALOG_CATEGORY_ATTRIBUTE = 'data-rustok-shop-category'",
        "'categories-v1'",
        "'new-products-4-v1'",
        "'new-products-12-v1'",
        "readShopArrival",
        "readShopCatalogPlan",
        "resolveShopCatalogSlots",
        "'00000000-0000-0000-0000-000000000000'",
        r"RegExp(r'^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$')",
        "data-fly-page-body",
        "data-rustok-page-builder-storefront",
        "class ShopCatalogBlocks",
        "class ShopArrival",
    ):
        assert marker in slots, f"pages slots missing `{marker}`"

    renderer = read(PAGES_RENDERER)
    assert "PublishedShopCatalogSlots? shopCatalog" in renderer
    assert "SHOP_CATALOG_ATTRIBUTE" in renderer

    screens = read(PAGES_SCREENS)
    for marker in (
        "class SectionHomeDecoration",
        "required this.fallback",
        "final Widget Function(VoidCallback onRetry) unavailable;",
        "ShopCatalogBlocks? shopCatalog",
        "if (landing.html.trim().isEmpty)",
        "widget.unavailable(_retry)",
        "readShopCatalogPlan(",
        "resolveShopCatalogSlots(",
        "buildLandingView(",
    ):
        assert marker in screens, f"pages screens missing `{marker}`"

    export = read(PAGES_EXPORT)
    assert "export 'src/section_home_slots.dart';" in export

    catalog_repository = read(CATALOG_REPOSITORY)
    for marker in (
        "Future<List<ShopCategoryOption>> shopCategoryOptions();",
        # The frozen `catalog()` signature belongs to the catalog contract;
        # the authored category travels through this sibling method.
        "Future<StorefrontCatalogPage> categoryCatalog({int page = 1, int perPage = 12, "
        "String? brandId, String? categoryId})",
    ):
        assert marker in catalog_repository, f"catalog repository missing `{marker}`"

    host = read(HOST)
    for marker in (
        "const storefrontMobileShopCategoriesQuery = r'''",
        "query MobileStorefrontShopCategories($locale: String!)",
        "shopPreview: true",
        "categoryOptions { value label name parentId imageUrl }",
        "Future<List<ShopCategoryOption>> shopCategoryOptions()",
        "'categoryId': normalizedCategoryId",
    ):
        assert marker in host, f"host missing `{marker}`"

    shop = read(CATALOG_SHOP)
    for marker in (
        "class ShopCategoryOption",
        "const int shopCategoryRootLimit = 8;",
        "const int shopCategoryChildLimit = 3;",
        "buildShopCategoryCards",
        "findShopCategoryLink",
        "category_id",
        # Category ids normalize exactly like web's `parsePricingUuid`.
        "'urn:uuid:'",
    ):
        assert marker in shop, f"shop categories missing `{marker}`"

    screens = read(CATALOG_SCREENS)
    for marker in (
        "class ShopScreen",
        "class ShopCatalogFallback",
        "class ShopCategoriesBlock",
        "class ShopNewProductsBlock",
        "class ShopOverviewUnavailable",
        "Text('Shop',",
        "'Explore our collection of products, variants, and curated bundles'",
        "'Browse catalog'",
        "'Search products in catalog...'",
        "'Search catalog'",
        "'Shop by category'",
        "'Categories are temporarily unavailable.'",
        "'Recently published products'",
        "'No products have been published for this shop yet.'",
        "'The published Shop page could not be loaded.'",
        "'The catalog is temporarily unavailable. Try again later.'",
        "'View all products'",
        "'Try again'",
        "'Category filter'",
        "initialCategoryId",
        "onFilterCategory",
        "categoryCatalog(page: requested, brandId: widget.initialBrandId, "
        "categoryId: widget.initialCategoryId)",
    ):
        assert marker in screens, f"catalog screens missing `{marker}`"

    router = read(ROUTER)
    for marker in (
        "const shopPath = '/shop';",
        "GoRoute(path: shopPath",
        "SectionHomeDecoration(",
        "section: 'SHOP'",
        "ShopCatalogFallback(",
        "queryParameters['category_id']",
        "initialCategoryId:",
        "onFilterCategory:",
        "_SurfaceLinkCard(title: 'Shop'",
    ):
        assert marker in router, f"router missing `{marker}`"
