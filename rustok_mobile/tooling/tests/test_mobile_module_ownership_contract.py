"""Mobile module ownership contract.

The Flutter hosts compose module surfaces; they do not own module transport,
module state or module UI. These checks lock the boundary that the storefront
host previously crossed (Catalog/Checkout documents and cart state lived in
`apps/rustok_frontend_mobile/lib/data`) so the next module cannot regress it.
"""

from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
WORKSPACE = REPO_ROOT / "rustok_mobile"
STOREFRONT_HOST = WORKSPACE / "apps/rustok_frontend_mobile/lib"
ADMIN_HOST = WORKSPACE / "apps/rustok_admin_mobile/lib"
PACKAGES = WORKSPACE / "packages"


def read(path: Path) -> str:
    return path.read_text(encoding="utf-8")


def dart_files(root: Path) -> list[Path]:
    return sorted(path for path in root.rglob("*.dart") if ".dart_tool" not in path.parts)


def test_hosts_declare_no_module_graphql_transport():
    for host in (STOREFRONT_HOST, ADMIN_HOST):
        for path in dart_files(host):
            source = read(path)
            assert "class GraphQl" not in source, f"{path} defines a module repository"
            documents = [
                line.strip()
                for line in source.splitlines()
                if line.strip().startswith(("query Mobile", "mutation Mobile"))
            ]
            if path.name != "storefront_context.dart":
                assert not documents, f"{path} owns module documents {documents}"
    # The only host-owned document is the host tenant identity read.
    context = read(STOREFRONT_HOST / "app_shell/storefront_context.dart")
    assert "query MobileStorefrontTenant" in context
    assert context.count("query Mobile") == 1


def test_catalog_owns_storefront_catalog_and_checkout_transport():
    catalog = PACKAGES / "rustok_catalog_mobile/lib/src"
    repository = read(catalog / "graphql_catalog_repository.dart")
    checkout = read(catalog / "graphql_checkout_repository.dart")

    for marker in (
        "class GraphQlStorefrontCatalogRepository extends StorefrontCatalogRepository",
        "const storefrontMobileCatalogQuery = r'''",
        "const storefrontMobileCatalogPageQuery = r'''",
        "const storefrontMobileCartQuery = r'''",
        "const storefrontMobileCreateCartMutation = r'''",
        "const storefrontMobileAddCartLineMutation = r'''",
        "const storefrontMobileUpdateCartLineMutation = r'''",
        "const storefrontMobileRemoveCartLineMutation = r'''",
    ):
        assert marker in repository, f"catalog repository missing `{marker}`"
    for marker in (
        "class GraphQlStorefrontCheckoutRepository implements StorefrontCheckoutRepository",
        "const storefrontMobileCheckoutCartQuery = r'''",
        "const storefrontMobileCheckoutMutation = r'''",
        "CheckoutSubmissionFailure? storefrontCheckoutSubmissionFailure(",
    ):
        assert marker in checkout, f"checkout repository missing `{marker}`"

    barrel = read(PACKAGES / "rustok_catalog_mobile/lib/rustok_catalog_mobile.dart")
    for exported in (
        "src/graphql_catalog_repository.dart",
        "src/graphql_checkout_repository.dart",
        "src/cart_id_store.dart",
        "src/checkout_attempt_store.dart",
    ):
        assert f"export '{exported}';" in barrel, f"catalog barrel does not export {exported}"

    # The host keeps composition only: client, locale and cart reference wiring.
    wiring = read(STOREFRONT_HOST / "wiring/storefront_catalog_wiring.dart")
    assert "GraphQlStorefrontCatalogRepository(" in wiring
    assert "GraphQlStorefrontCheckoutRepository(" in wiring
    assert "cartIdStore: ref.watch(storefrontCartIdStoreProvider)" in wiring
    assert "const storefrontMobile" not in wiring


def test_secure_storage_capability_has_one_owner():
    declarations: list[Path] = []
    for path in dart_files(PACKAGES) + dart_files(WORKSPACE / "apps"):
        if "flutter_secure_storage" in read(path):
            declarations.append(path)
    assert declarations == [PACKAGES / "app_storage/lib/src/secure_value_store.dart"]

    for manifest in sorted(PACKAGES.glob("*/pubspec.yaml")) + sorted(
        (WORKSPACE / "apps").glob("*/pubspec.yaml")
    ):
        source = read(manifest)
        if "flutter_secure_storage" in source:
            assert manifest == PACKAGES / "app_storage/pubspec.yaml", manifest


def test_comments_owns_comment_authoring_ui_and_identity():
    comments = PACKAGES / "rustok_comments_mobile"
    composer = read(comments / "lib/src/composer.dart")
    identity = read(comments / "lib/src/submission_identity.dart")
    blog = read(PACKAGES / "rustok_blog_mobile/lib/src/screens.dart")
    blog_repository = read(PACKAGES / "rustok_blog_mobile/lib/src/repository.dart")

    assert "class CommentComposer extends StatefulWidget" in composer
    assert "class CommentSubmission" in composer
    assert "class CommentSubmissionJournal" in identity
    assert "Map<String, Object?> plainTextCommentDocument(String text)" in identity
    assert "String newCommentCommandId()" in identity

    # The composer never performs the request itself.
    assert "package:graphql" not in composer
    assert "client.mutate" not in composer
    assert "final Future<void> Function(CommentSubmission submission) onSubmit;" in composer

    # Blog consumes the Comments surface instead of re-implementing it.
    assert "package:rustok_comments_mobile/rustok_comments_mobile.dart" in blog
    assert "CommentComposer(" in blog
    assert "plainTextCommentDocument(content)" in blog_repository
    assert "package:rustok_comments_mobile/rustok_comments_mobile.dart" in blog_repository

    blog_manifest = read(PACKAGES / "rustok_blog_mobile/pubspec.yaml")
    assert "rustok_comments_mobile:" in blog_manifest
    workspace = read(WORKSPACE / "pubspec.yaml")
    for member in (
        "packages/app_storage",
        "packages/rustok_comments_mobile",
    ):
        assert f"  - {member}\n" in workspace
