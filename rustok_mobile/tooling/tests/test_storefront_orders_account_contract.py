"""Source-backed checks for storefront order access and account return routing."""

from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


ORDER = "rustok_mobile/packages/rustok_order_mobile/lib/src/"
ROUTER = "rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart"
SHELL = "rustok_mobile/apps/rustok_frontend_mobile/lib/app_shell/storefront_shell_page.dart"
COMMERCE = "crates/modules/rustok-commerce/src/graphql/query.rs"
ERRORS = "crates/libs/rustok-api/src/graphql/errors.rs"


def test_order_access_codes_match_rust_and_reject_ambiguous_graphql_errors():
    repository = read(ORDER + "repository.dart")
    server = read(COMMERCE)
    errors = read(ERRORS)
    for code in ('UNAUTHENTICATED', 'PERMISSION_DENIED'):
        assert f"'{code}' => OrderAccess." in repository
        assert f'"{code}"' in errors
    assert 'error.linkException != null || error.graphqlErrors.isEmpty' in repository
    assert 'current == null || (access != null && access != current)' in repository
    assert 'if (access != null) throw OrderAccessException(access);' in repository
    assert 'throw exception;' in repository
    assert 'async fn storefront_order(' in server
    assert 'async fn storefront_orders(' in server
    assert 'ok_or_else(<FieldError as GraphQLError>::unauthenticated)' in server
    assert '"Order does not belong to the current customer"' in server
    assert 'Err(rustok_order::error::OrderError::OrderNotFound(_)) => return Ok(None)' in server


def test_order_pagination_and_detail_selectors_match_the_owner():
    repository = read(ORDER + 'repository.dart')
    screens = read(ORDER + 'screens.dart')
    server = read(COMMERCE)
    service = read('crates/modules/rustok-order/src/services/order.rs')
    for root in ('storefront_orders', 'orders'):
        start = server.index(f'    async fn {root}(')
        end = server.index('    async fn ', start + 1)
        resolver = server[start:end]
        assert 'let page = ' in resolver
        assert 'let per_page = ' in resolver
        assert 'has_next: page * per_page < total' in resolver
    assert 'let offset = page.saturating_sub(1).saturating_mul(per_page)' in service
    assert 'if offset >= total' in service
    assert 'const orderPageSize = 20;' in repository
    assert 'const maxOrderPage = 0x7fffffff;' in repository
    assert 'page < 1 || page > maxOrderPage' in repository
    assert 'receivedPage is! int || receivedPage != requestedPage' in repository
    assert 'receivedPerPage is! int || receivedPerPage != orderPageSize' in repository
    assert 'hasNext != (requestedPage * orderPageSize < total)' in repository
    assert '(hasNext && items.isEmpty)' in repository
    assert 'order.id.toLowerCase() != subject.toLowerCase()' in repository
    assert '_hasNext = page.hasNext && _page < maxOrderPage;' in screens
    assert 'if (_hasNext) _page++;' in screens
    assert 'request != _request' in screens
    assert 'order.id.trim().toLowerCase() != subject.toLowerCase()' in screens


def test_customer_sign_in_permission_denial_and_generic_retry_are_separate():
    screens = read(ORDER + "screens.dart")
    assert 'this.onSignIn' in screens
    assert 'surface == OrderSurface.storefront && access == OrderAccess.unauthenticated' in screens
    assert 'Sign in to view this order.' in screens
    assert 'Sign in to view your orders.' in screens
    assert 'You do not have access to this order.' in screens
    assert 'You do not have permission to view orders.' in screens
    assert 'if (guest && onSignIn != null)' in screens
    assert 'if (!guest && !forbidden)' in screens
    assert 'Orders are unavailable' in screens
    assert 'Order not found' in screens
    assert 'if (orderAccessFailure(error) != null)' in screens
    assert '_items.clear(); _seen.clear(); _page = 1; _hasNext = false;' in screens


def test_account_return_targets_and_checkout_orders_navigation_are_canonical():
    router = read(ROUTER)
    shell = read(SHELL)
    assert "queryParameters: {\n  'return_to':" in router
    assert 'if (uri.path != accountPath) return null;' in router
    assert 'on FormatException { return null; }' in router
    assert 'values == null || values.length != 1' in router
    assert 'RegExp(r\'^/orders(?:/[A-Za-z0-9_-]+)?$\')' in router
    assert 'storefrontAccountSignInPath(orderId: state.pathParameters[\'id\'])' in router
    assert 'onSignIn: () => context.go(storefrontAccountSignInPath())' in router
    assert 'onOpenOrder: (id) => context.go(storefrontOrderPath(id))' in router
    assert 'storefrontAccountReturnPath(current) == returnTo' in router
    assert 'await container.read(storefrontAuthSessionStoreProvider).write(session);' in router
    assert 'router.go(returnTo!);' in router
    assert 'if (returnTo == null && !email.hasError) return account;' in router
    assert 'if (returnTo != null) TextButton' in router
    assert 'if (email.hasError) ListTile' in router
    assert "GoRoute(path: '$accountPath/orders', redirect: (_, __) => ordersPath)" in router
    assert 'path == ordersPath || path.startsWith(\'$ordersPath/\')' in shell
