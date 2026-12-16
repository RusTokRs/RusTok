"""Source-backed contracts for the mobile Pricing package and its storefront host.

The mobile documents, admission/quote assertions, screen copy and host wiring
must stay aligned with the commerce owner resolvers
(`crates/modules/rustok-commerce`), the Next.js storefront client
(`apps/next-frontend/packages/rustok-pricing`) and its English message
catalog (`apps/next-frontend/messages/en.ftl`).
"""

import re
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]

PACKAGE = "rustok_mobile/packages/rustok_pricing_mobile/lib/src/"
STOREFRONT_ROUTER = "rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart"
STOREFRONT_CONTEXT = "rustok_mobile/apps/rustok_frontend_mobile/lib/app_shell/storefront_context.dart"
STOREFRONT_SURFACE_REGISTRY = (
    "rustok_mobile/apps/rustok_frontend_mobile/lib/registry/storefront_surface_registry.dart"
)
WORKSPACE_PUBSPEC = "rustok_mobile/pubspec.yaml"

OWNER_QUERY = "crates/modules/rustok-commerce/src/graphql/query.rs"
OWNER_TYPES = "crates/modules/rustok-commerce/src/graphql/types.rs"

NEXT_API = "apps/next-frontend/packages/rustok-pricing/src/api.ts"
NEXT_CORE = "apps/next-frontend/packages/rustok-pricing/src/core.ts"
NEXT_DETAIL = "apps/next-frontend/packages/rustok-pricing/src/components/pricing-product-detail.tsx"
NEXT_MESSAGES = "apps/next-frontend/messages/en.ftl"

FORBIDDEN_DOCUMENT_MARKERS = ("/api/flutter", "/api/mobile", "tenantId:", "$tenantId")


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


def dart_const(source: str, name: str) -> str:
    match = re.search(rf"const\s+{re.escape(name)}\s*=\s*r'''(?P<body>.*?)''';", source, re.DOTALL)
    assert match is not None, f"missing Dart const `{name}`"
    return match.group("body")


def test_owner_resolvers_back_every_mobile_document() -> None:
    owner = read(OWNER_QUERY)
    for marker in (
        "async fn storefront_pricing_catalog",
        "async fn storefront_pricing_channels",
        "async fn storefront_active_price_lists",
        "async fn storefront_pricing_product",
        "require_module_enabled(ctx, MODULE_SLUG).await?",
        "require_storefront_channel_enabled(ctx).await?",
        "page: page.unwrap_or(1)",
        "per_page: per_page.unwrap_or(8)",
        "Product visibility and real base-price coverage from the Pricing owner",
    ):
        assert marker in owner, f"commerce pricing resolver missing `{marker}`"
    types = read(OWNER_TYPES)
    for marker in (
        "pub struct GqlPricingChannelOption",
        "pub struct GqlActivePriceListOption",
        "pub struct GqlStorefrontPricingCatalog",
        "pub struct GqlPricingProductDetail",
        "pub struct GqlPricingResolutionContext",
        "pub struct GqlPricingEffectivePrice",
        "pub struct GqlPricingVariant",
        "pub resolution_context: Option<GqlPricingResolutionContext>",
        "pub effective_price: Option<GqlPricingEffectivePrice>",
        "pub quantity: i32",
        "pub currencies: Vec<String>",
    ):
        assert marker in types, f"commerce pricing types missing `{marker}`"


def test_next_client_semantics_and_copy_are_the_reference() -> None:
    api = read(NEXT_API)
    for marker in (
        "storefrontPricingCatalog(locale: $locale, channelId: $channelId, channelSlug: $channelSlug, page: 1, perPage: 8)",
        "storefrontPricingChannels",
        "storefrontActivePriceLists(channelId: $channelId, channelSlug: $channelSlug)",
        "storefrontPricingProduct(",
        "resolutionContext { currencyCode regionId priceListId channelId channelSlug quantity }",
        "effectivePrice {",
        "assertPricingQuoteResponse",
        "normalizePricingQuery",
    ):
        assert marker in api, f"Next pricing api missing `{marker}`"
    core = read(NEXT_CORE)
    for marker in (
        "export function parsePricingUuid",
        "export function normalizePricingQuery",
        "export function assertPricingQuoteResponse",
        "export function pricingContextQuery",
        "export function updatePricingContext",
        "export function pricingCurrencies",
        "export function pricingVariantView",
        "A currency is required for the requested pricing context",
        "Pricing quantity must be a positive 32-bit integer",
        "Pricing returned a quote for an inspection request",
        "Pricing quote response does not match the requested currency and quantity",
        "Pricing quote response does not match the requested scope",
        "No currency means inspection",
        "Region currency is owner-constrained",
        "A previously selected list is not implicitly eligible for another channel",
        "never a substitute selling price",
    ):
        assert marker in core, f"Next pricing core missing `{marker}`"
    detail = read(NEXT_DETAIL)
    assert "Variant Price Matrix" in detail
    assert "Base Price" in detail
    assert "Effective Price" in detail
    assert "No variants." in detail
    messages = read(NEXT_MESSAGES)
    for marker in (
        "Pricing-title = Public pricing atlas from the pricing module",
        "Pricing-subtitle = This storefront route reads pricing visibility, currency coverage and sale markers through the pricing-owned package.",
        "Pricing-currentChannel = Current channel",
        "Pricing-resetContext = Reset price context",
        "Pricing-invalidRequest = The price context in this link is invalid. Reset it before requesting prices.",
        "Pricing-selectedProductDetail = Selected Product Detail",
        "Pricing-productPricingCatalog = Product Pricing Catalog",
        "Pricing-totalProducts = Total products: { $total }",
        "Pricing-noProductsFound = No products found",
        "Pricing-failedToLoad = Failed to load pricing data",
    ):
        assert marker in messages, f"en.ftl Pricing copy missing `{marker}`"


def test_mobile_documents_mirror_owner_operations_without_mobile_only_context() -> None:
    repository = read(PACKAGE + "repository.dart")
    catalog = dart_const(repository, "mobilePricingCatalogQuery")
    assert re.search(r"storefrontPricingCatalog\s*\(", catalog)
    assert re.search(r"storefrontPricingChannels\s*(?:\(|\{)", catalog)
    assert re.search(r"storefrontActivePriceLists\s*\(", catalog)
    assert "page: 1, perPage: 8" in catalog
    assert "items { id title handle sellerId vendor productType createdAt publishedAt variantCount saleVariantCount currencies }" in catalog
    product = dart_const(repository, "mobilePricingProductQuery")
    assert re.search(r"storefrontPricingProduct\s*\(", product)
    assert "$handle: String!" in product
    assert "$currencyCode: String" in product
    assert "$quantity: Int" in product
    assert "resolutionContext { currencyCode regionId priceListId channelId channelSlug quantity }" in product
    for document in (catalog, product):
        for forbidden in FORBIDDEN_DOCUMENT_MARKERS:
            assert forbidden not in document, f"document contains `{forbidden}`"


def test_mobile_repository_fails_closed_on_admission_and_quotes() -> None:
    repository = read(PACKAGE + "repository.dart")
    for marker in (
        "String parsePricingUuid(String value)",
        "PricingQuery normalizePricingQuery(PricingQuery query)",
        "PricingQuery pricingContextQuery(PricingQuery context)",
        "PricingQuery withChannel(String? channelId, List<PricingChannelOption> channels)",
        "PricingQuery withCurrencyCode(String currencyCode)",
        "List<String> pricingCurrencies(Set<String> discovered, String? selected)",
        "pricingVariantView(",
        "bool validResolvedAt(String value)",
        "void assertPricingQuoteResponse(PricingProductDetail product, PricingQuery query)",
        "FormatException('A non-nil pricing/SKU UUID is required')",
        "FormatException('Pricing currency must be a three-letter code')",
        "FormatException('Pricing quantity must be a positive 32-bit integer')",
        "FormatException('A currency is required for the requested pricing context')",
        "FormatException('Pricing channel must not be empty')",
        "'Pricing returned a quote for an inspection request'",
        "'Pricing quote response does not match the requested currency and quantity'",
        "'Pricing quote response does not match the requested scope'",
        "FormatException('Pricing returned a noncanonical UUID')",
        "quantity < 1 || quantity > 2147483647",
        "normalized == '00000000-0000-0000-0000-000000000000'",
        "normalizePricingQuery(pricingContextQuery(rawQuery))",
        "assertPricingQuoteResponse(selectedProduct, query)",
        "FetchPolicy.networkOnly",
        "priceListId: null",
        "regionId: blank || changed ? null : regionId",
    ):
        assert marker in repository, f"repository missing `{marker}`"
    # Inspection conversion drops quote-only intent before admission.
    conversion = repository.split("PricingQuery pricingContextQuery", 1)[1].split("\n}", 1)[0]
    assert "quantity" in conversion
    assert "regionId" in conversion


def test_mobile_screens_keep_web_copy_and_discovery_survival() -> None:
    screens = read(PACKAGE + "screens.dart")
    for marker in (
        "Public pricing atlas from the pricing module",
        "This storefront route reads pricing visibility, currency coverage and sale markers through the pricing-owned package.",
        "Current channel",
        "Reset price context",
        "The price context in this link is invalid. Reset it before requesting prices.",
        "Selected Product Detail",
        "Clear selection",
        "Product Pricing Catalog",
        "Total products: ${data.products.total}",
        "No products found",
        "Failed to load pricing data",
        "Enter a whole quantity from 1 to 2147483647.",
        "VARIANT PRICE MATRIX",
        "No variants.",
        "Inspect prices",
        "Selected",
        "'Base ${base == null",
        "'On Sale'",
        "'Standard'",
        "required this.onBack",
        "pricingRepositoryProvider",
        "_request",
        "_channels = data.availableChannels",
        "_loadFailed = true",
        "_invalidContext = true",
        "withSelectedHandle(null)",
        "withQuantity(parsed)",
    ):
        assert marker in screens, f"screens missing `{marker}`"


def test_storefront_host_mounts_pricing_and_keeps_admin_unmounted() -> None:
    router = read(STOREFRONT_ROUTER)
    assert "const pricingPath = '/pricing';" in router
    assert "pricingRepositoryProvider.overrideWithValue" in router
    assert "PricingScreen(" in router
    assert "onBack: () => context.go(homePath)" in router
    assert "StorefrontMountedSurfaceKind.pricing => pricingPath" in router
    context = read(STOREFRONT_CONTEXT)
    assert "storefrontPricingRepositoryProvider" in context
    assert "GraphQlPricingRepository(" in context
    registry = read(STOREFRONT_SURFACE_REGISTRY)
    assert "'rustok_pricing' => StorefrontMountedSurfaceKind.pricing" in registry
    workspace = read(WORKSPACE_PUBSPEC)
    assert "- packages/rustok_pricing_mobile" in workspace

    # Pricing is a dual-surface module, but mobile admin keeps the operator
    # boundary: only business order/notification surfaces are mounted there.
    admin_router = read("rustok_mobile/apps/rustok_admin_mobile/lib/routes/app_router.dart")
    assert "pricingPath" not in admin_router
    assert "PricingRepository" not in admin_router
