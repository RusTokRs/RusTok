"""Source-backed contracts for the mobile Pages package (published landings).

The mobile document, structural renderer and host route must stay aligned
with the pages owner read (`crates/modules/rustok-pages`), the static
publish tag allow-list (`rustok-page-builder`) and the Next.js storefront
page route (`apps/next-frontend`).
"""

from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


PAGES = "rustok_mobile/packages/rustok_pages_mobile/lib/src/"
ROUTER = "rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart"
OWNER_QUERY = "crates/modules/rustok-pages/src/graphql/query.rs"
OWNER_TYPES = "crates/modules/rustok-pages/src/graphql/types.rs"
OWNER_POLICY = "crates/modules/rustok-page-builder/src/static_publish_policy.rs"
NEXT_QUERY = "apps/next-frontend/packages/rustok-pages/src/api/page-query.ts"
NEXT_API = "apps/next-frontend/packages/rustok-pages/src/api/pages.ts"
NEXT_CONTENT = (
    "apps/next-frontend/packages/rustok-pages/src/components/page-builder-content.tsx"
)
NEXT_ROUTE = "apps/next-frontend/src/app/[locale]/pages/[slug]/page.tsx"
NEXT_NOT_FOUND = "apps/next-frontend/src/app/[locale]/not-found.tsx"
NEXT_ERROR = "apps/next-frontend/src/app/[locale]/error.tsx"


def test_owner_page_read_backs_the_mobile_document() -> None:
    query = read(OWNER_QUERY)
    for marker in (
        "async fn page_by_slug",
        "require_public_pages_channel_enabled(ctx).await?",
        "get_public_by_slug_with_locale_fallback",
        "Ok(page.map(Into::into))",
    ):
        assert marker in query, f"owner pages query missing `{marker}`"
    types = read(OWNER_TYPES)
    for marker in (
        "pub struct GqlPublishedLanding",
        "pub html: String",
        "pub css: String",
        "pub artifact_hash: String",
        "pub struct GqlPageTranslation",
        "pub title: Option<String>",
        "pub meta_title: Option<String>",
        "pub meta_description: Option<String>",
        "async fn landing(&self, ctx: &Context<'_>) -> Result<Option<GqlPublishedLanding>>",
    ):
        assert marker in types, f"owner pages types missing `{marker}`"

    # The renderer only ever meets the static-publish allow-list: the owner
    # refuses every other tag (and the dangerous component types outright).
    policy = read(OWNER_POLICY)
    for marker in (
        "const ALLOWED_TAGS: &[&str] = &[",
        '"blockquote"',
        '"figcaption"',
        '"h1"',
        '"picture"',
        '"textarea"',
        '"video"',
        "const DANGEROUS_COMPONENT_TYPES: &[&str] = &[",
        '"iframe"',
        '"script"',
        "const FORBIDDEN_ATTRIBUTES: &[&str] = &[",
        '"style"',
    ):
        assert marker in policy, f"static publish policy missing `{marker}`"


def test_next_page_route_semantics_and_copy_are_the_reference() -> None:
    query = read(NEXT_QUERY)
    for marker in (
        "selectedPage: pageBySlug(slug: $pageSlug, locale: $locale, tenantId: $tenantId)",
        "$pageSlug: String!",
        "translation {",
        "metaTitle",
        "metaDescription",
        "landing {",
        "artifactHash",
        "if (response.errors?.length)",
        'throw new Error(response.errors[0]?.message || "Page query failed")',
        '["draft", "published", "archived"].includes(page.status)',
        'throw new Error("Invalid page query response")',
        'throw new Error("Invalid published landing in page query response")',
    ):
        assert marker in query, f"next page query missing `{marker}`"
    api = read(NEXT_API)
    assert "query: STOREFRONT_PAGE_QUERY" in api
    route = read(NEXT_ROUTE)
    for marker in (
        'const landing = page?.status === "published" ? page.landing : null;',
        "if (!landing) {",
        "notFound();",
        "page?.translation?.title || page?.translation?.metaTitle || slug",
    ):
        assert marker in route, f"next page route missing `{marker}`"
    content = read(NEXT_CONTENT)
    for marker in (
        "dangerouslySetInnerHTML={{ __html: html }}",
        "scopeLandingCss",
        "data-fly-page-body",
    ):
        assert marker in content, f"page builder content missing `{marker}`"
    not_found = read(NEXT_NOT_FOUND)
    for marker in (
        "Page not found",
        "Sorry, the page you are looking for doesn&apos;t exist, was removed, or is temporarily unavailable.",
        "Storefront Home",
        "Search Catalog",
    ):
        assert marker in not_found, f"next not-found copy missing `{marker}`"
    error = read(NEXT_ERROR)
    for marker in (
        "Something went wrong",
        "We could not complete your request. Please try again.",
        "Try again",
        "Go to Home",
    ):
        assert marker in error, f"next error copy missing `{marker}`"


def test_mobile_pages_document_renderer_and_host_route() -> None:
    repository = read(PAGES + "repository.dart")
    for marker in (
        "const pagesPageQuery = r'''",
        "pageBySlug(slug: $slug, locale: $locale, tenantId: $tenantId)",
        "id version status effectiveLocale",
        "translation { locale title slug metaTitle metaDescription }",
        "landing { locale html css artifactHash }",
        "abstract interface class PagesRepository",
        "Future<PublishedPage?> page(String slug);",
        "final pagesRepositoryProvider",
        "if (data['pageBySlug'] == null) return null;",
        "const {'draft', 'published', 'archived'}",
        "Page status is invalid",
        "Published landing response is invalid",
        "Page translation response is invalid",
        "FetchPolicy.networkOnly",
    ):
        assert marker in repository, f"pages repository missing `{marker}`"

    renderer = read(PAGES + "renderer.dart")
    for marker in (
        "List<LandingNode> parseLandingHtml(String html)",
        "sealed class LandingNode",
        "class LandingText extends LandingNode",
        "class LandingElement extends LandingNode",
        "Widget buildLandingView(",
        "'blockquote'",
        "'figcaption'",
        "'h1'",
        "'picture'",
        "'textarea'",
        "'video'",
        "Image.network(",
        "onOpenPath",
        "decodeLandingEntities",
    ):
        assert marker in renderer, f"pages renderer missing `{marker}`"

    screens = read(PAGES + "screens.dart")
    for marker in (
        "class PageScreen extends ConsumerStatefulWidget",
        "const _copyPageNotFound = 'Page not found';",
        "const _copyNotFoundHint",
        "is temporarily unavailable.",
        "const _copyStorefrontHome = 'Storefront Home';",
        "const _copySearchCatalog = 'Search Catalog';",
        "const _copyErrorTitle = 'Something went wrong';",
        "const _copyErrorHint = 'We could not complete your request. Please try again.';",
        "const _copyGoToHome = 'Go to Home';",
        "'page-screen'",
        "'page-not-found'",
        "'page-error'",
        "'page-retry'",
        "buildLandingView(",
        "translation?.title ?? translation?.metaTitle ?? widget.slug",
        "page.status != 'published'",
    ):
        assert marker in screens, f"pages screens missing `{marker}`"

    router = read(ROUTER)
    assert "const pagesPath = '/pages';" in router
    assert "GoRoute(path: '$pagesPath/:slug'" in router
    assert "PageScreen(" in router
    assert "String? _pagesNotificationPath(Uri uri, List<String> segments)" in router
    assert "if (segments.first == 'pages') return _pagesNotificationPath(uri, segments);" in router
    assert "return '$pagesPath/$slug';" in router
