"""Owner, Next and mobile contract for the assigned storefront home landing."""

from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]

PAGES_QUERY = "crates/modules/rustok-pages/src/graphql/query.rs"
PAGES_TYPES = "crates/modules/rustok-pages/src/graphql/types.rs"
NEXT_PAGE_QUERY = (
    "apps/next-frontend/packages/rustok-pages/src/api/page-query.ts"
)
NEXT_HOME_ROUTE = "apps/next-frontend/src/app/[locale]/page.tsx"
PAGES_REPOSITORY = (
    "rustok_mobile/packages/rustok_pages_mobile/lib/src/repository.dart"
)
HOST_CONTEXT = (
    "rustok_mobile/apps/rustok_frontend_mobile/lib/app_shell/storefront_context.dart"
)
ROUTER = "rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart"
HOME_REGISTRY = "rustok_mobile/tooling/tests/test_storefront_home_registry_contract.py"


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


def test_owner_home_query_is_the_assigned_published_projection() -> None:
    query = read(PAGES_QUERY)
    # The owner gates the pages module server-side before any home read.
    assert "require_modules_enabled(ctx, &modules)" in query
    assert "async fn storefront_home_page" in query
    assert "storefront_home_with_cache" in query

    types = read(PAGES_TYPES)
    home_start = types.index("pub struct GqlPublishedHomePage")
    home_block = types[home_start : types.index("}", home_start)]
    assert "pub title: Option<String>" in home_block
    assert "pub description: Option<String>" in home_block
    # The home landing is non-null whenever a home exists.
    assert "pub landing: GqlPublishedLanding" in home_block
    assert "pub landing: Option<GqlPublishedLanding>" not in home_block


def test_next_home_read_is_optional_and_falls_back_to_the_builtin_home() -> None:
    page_query = read(NEXT_PAGE_QUERY)
    assert "export const STOREFRONT_HOME_PAGE_QUERY" in page_query
    assert "query StorefrontHomePage($locale: String)" in page_query
    assert "storefrontHomePage(locale: $locale)" in page_query
    assert "title" in page_query
    assert "description" in page_query
    assert "landing { locale html css artifactHash }" in page_query

    reader_start = page_query.index("export function readStorefrontHomePage")
    reader = page_query[reader_start : page_query.index("function assertPublishedLanding")]
    assert 'throw new Error("Published home query failed")' in reader
    assert "if (home === null) return null;" in reader
    assert '"Invalid published home response"' in reader
    assert "assertPublishedLanding(home.landing);" in reader

    route = read(NEXT_HOME_ROUTE)
    # Module gate before the read, and any failure preserves the built-in home.
    assert 'if (!modules.includes("pages")) return null;' in route
    assert "return await fetchPublishedHomePage(locale, tenantSlug);" in route
    assert (
        "// A missing or unavailable optional landing preserves the built-in "
        "storefront home."
    ) in route
    assert "} catch {" in route
    # An assigned home renders only the landing; the built-in home is the fallback.
    assert "if (assigned) {" in route
    assert "const { landing } = assigned;" in route
    assert "<PageBuilderContent" in route
    assert "html={landing.html}" in route


def test_mobile_home_reads_the_landing_and_preserves_the_registry_fallback() -> None:
    repository = read(PAGES_REPOSITORY)
    for marker in (
        "class PublishedHomePage",
        "final String? title",
        "final String? description",
        "final PublishedLanding landing",
        "Future<PublishedHomePage?> home();",
        "const storefrontHomePageQuery = r'''",
        "query MobileStorefrontHome($locale: String)",
        "storefrontHomePage(locale: $locale)",
        "title description landing { locale html css artifactHash }",
        "if (!data.containsKey('storefrontHomePage'))",
        "if (data['storefrontHomePage'] == null) return null;",
        "Published home response is invalid",
        "Published landing response is invalid",
        "if (payload['title'] != null && payload['title'] is! String)",
        "if (payload['description'] != null && payload['description'] is! String)",
    ):
        assert marker in repository, f"pages repository missing `{marker}`"

    # The host must actually provide the repository (the page route reads it too).
    context = read(HOST_CONTEXT)
    assert "import 'package:rustok_pages_mobile/rustok_pages_mobile.dart';" in context
    assert "final storefrontPagesRepositoryProvider = Provider<PagesRepository>" in context
    assert "GraphQlPagesRepository(" in context

    router = read(ROUTER)
    for marker in (
        "PagesRepository? pagesRepository",
        "pagesRepositoryProvider.overrideWithValue(pagesRepository ?? ref.watch(storefrontPagesRepositoryProvider))",
        "class StorefrontHomePage extends ConsumerStatefulWidget",
        "Future<void>.microtask(_loadHome);",
        "'rustok_pages'",
        "A missing or unavailable optional landing preserves the built-in storefront home.",
        "buildLandingView(",
        "parseLandingHtml(",
        "onOpenPath: (path) => _openPagePath(context, path)",
    ):
        assert marker in router, f"router missing `{marker}`"
    # The registry-tile fallback stays the home contract's source of truth.
    assert "const _StorefrontModuleLinksCard(registry: storefrontSurfaceRegistry)" in router
    home_registry = read(HOME_REGISTRY)
    assert "_StorefrontModuleLinksCard" in home_registry
