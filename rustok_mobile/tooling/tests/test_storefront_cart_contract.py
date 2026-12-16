from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


def test_storefront_cart_writes_use_module_owned_cart_id_store() -> None:
    wiring = read("rustok_mobile/apps/rustok_frontend_mobile/lib/wiring/storefront_catalog_wiring.dart")
    context = read("rustok_mobile/apps/rustok_frontend_mobile/lib/app_shell/storefront_context.dart")
    store = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/cart_id_store.dart")
    repo = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/graphql_catalog_repository.dart")

    # Catalog owns the cart reference record; the host only selects the
    # durable backing and supplies the shared client/locale.
    assert "abstract interface class StorefrontCartIdStore" in store
    assert "abstract interface class StorefrontCartIdPersistence" in store
    assert "class DurableStorefrontCartIdStore implements StorefrontCartIdStore" in store
    assert "class FileStorefrontCartIdPersistence implements StorefrontCartIdPersistence" in store
    assert "abstract interface class StorefrontCartIdStore" not in context
    assert "storefrontCartIdStoreProvider" in wiring
    assert "SecureStorefrontCartIdStore(storage: ref.watch(storefrontSecureStorageProvider)" in wiring
    assert "final StorefrontCartIdStore _cartIdStore" in repo
    assert "await _cartIdStore.write(id)" in repo
    assert "await _cartIdStore.ready()" in repo
    assert "String? _activeCartId" not in repo


def test_storefront_catalog_package_does_not_fallback_product_id_as_variant_id() -> None:
    product = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/product_summary.dart")
    screens = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/catalog_screens.dart")

    assert "String get cartVariantId => variantId ?? id" not in product
    assert "bool get canAddToCart" in product
    assert "StorefrontAddCartLineDraft(variantId: variantId)" in screens
    assert "StorefrontAddCartLineDraft(variantId: product.id)" not in screens


def test_storefront_checkout_ui_is_module_owned_and_host_only_wires_it() -> None:
    router = read("rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart")
    checkout = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/checkout.dart")
    adapter = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/graphql_checkout_repository.dart")

    assert "StorefrontCheckoutScreen(" in router
    assert "storefrontCartIdStoreProvider" in router
    assert "storefrontCheckoutCartReference(state.uri)" in router
    assert "storefrontCheckoutRepositoryProvider.overrideWithValue" in router
    assert "onConfirmed: (id)" in router
    assert "await store.clearIfMatches(id)" in router
    assert "container.invalidate(cartLinesProvider)" in router
    assert "container.invalidate(cartSummaryProvider)" in router
    assert "class StorefrontCheckoutScreen" in checkout
    assert "class StorefrontCheckoutScreen" not in router
    assert "class GraphQlStorefrontCheckoutRepository" in adapter
    assert "/api/flutter" not in router
    assert "/api/mobile" not in router


def test_storefront_checkout_reference_and_retry_contract() -> None:
    checkout = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/checkout.dart")
    router = read("rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart")

    assert "expectedCartId!.toLowerCase() != id.toLowerCase()" in checkout
    assert "key = _attemptKey = widget.attemptStore == null ? newCheckoutAttemptKey()" in checkout
    assert "keyFor(cart.id, checkoutInputFingerprint(input, widget.locale))" in checkout
    assert "await widget.attemptStore!.clear(cart.id)" in checkout
    assert "await widget.onConfirmed!(cart.id)" in checkout
    assert "await Future.wait(cleanup)" in checkout
    assert "CheckoutAttemptConflict" in checkout
    assert "if (transmitted)" in checkout
    assert "_unconfirmedInput ?? CheckoutInput" in checkout
    assert "checkoutSelections" in checkout
    assert "_attemptLocale = widget.locale" in checkout
    assert "_attemptLocale != widget.locale" in checkout
    assert "oldWidget.cartId?.toLowerCase() != widget.cartId?.toLowerCase()" in checkout
    assert "values.length == 1 && _isUuid(values.single) ? values.single : ''" in router
    assert "cart: $cartId" not in router


def test_admin_host_does_not_mount_mobile_devops() -> None:
    router = read("rustok_mobile/apps/rustok_admin_mobile/lib/routes/app_router.dart")
    pubspec = read("rustok_mobile/apps/rustok_admin_mobile/pubspec.yaml")
    workspace = read("rustok_mobile/pubspec.yaml")

    assert "rustok_modules_mobile" not in pubspec
    assert "rustok_modules_mobile" not in workspace
    assert "modules:manage" not in router
    assert "ModulesRecoveryScreen" not in router
    assert "toggleModule" not in router
    assert "OrdersScreen(surface: OrderSurface.admin" in router


def test_storefront_checkout_persists_only_tenant_cart_retry_proof() -> None:
    context = read("rustok_mobile/apps/rustok_frontend_mobile/lib/wiring/storefront_catalog_wiring.dart")
    router = read("rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart")
    checkout = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/checkout.dart")
    adapter = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/graphql_checkout_repository.dart")
    store = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/checkout_attempt_store.dart")
    manifest = read("rustok_mobile/packages/rustok_catalog_mobile/pubspec.yaml")

    assert "storefrontCheckoutAttemptStoreProvider" in context
    assert "rustok.mobile.storefront.checkout-attempt:" in context
    assert "ref.watch(storefrontRuntimeContextProvider).tenantSlug" in context
    assert "attemptStore: ref.watch(storefrontCheckoutAttemptStoreProvider)" in router
    assert "input.graphQlInput(locale)" in adapter
    assert "graphQlInput(String locale)" in checkout
    assert "crypto: ^3.0.7" in manifest
    assert "sha256.convert" in checkout
    assert "jsonDecode(input.metadata)" in checkout
    assert "storage.read(_key(cartId))" in store
    assert "storage.write(_key(cartId), jsonEncode({'key': attempt, 'fingerprint': fingerprint}))" in store
    assert "if (fingerprint != requested) throw const CheckoutAttemptConflict()" in store
    assert "throw const CheckoutAttemptUnavailable()" in store
    assert "storage.delete(_key(cartId))" in store
    assert "_serial" in store
    assert "fullName" not in store and "email" not in store


def test_storefront_checkout_recovers_only_a_saved_identity_for_inactive_carts() -> None:
    checkout = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/checkout.dart")
    router = read("rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart")
    context = read("rustok_mobile/apps/rustok_frontend_mobile/lib/wiring/storefront_catalog_wiring.dart")
    store = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/checkout_attempt_store.dart")
    rust_cart = read("crates/modules/rustok-cart/src/services/cart/helpers.rs")
    rust_checkout = read("crates/modules/rustok-commerce/src/services/staged_checkout.rs")

    assert "bool get recoverable => status == 'checking_out' || status == 'completed'" in checkout
    assert "abstract interface class CheckoutAttemptRecovery" in checkout
    assert "allowInactive: _recovering" in checkout
    assert "recovery as CheckoutAttemptRecovery).existing" in checkout
    assert "CheckoutAttemptMissing" in checkout
    assert "onOpenOrders" in checkout and "onOpenOrders: () => context.go(ordersPath)" in router
    assert "storefrontCheckoutRecoveryProvider" in context and "storefrontCheckoutRecoveryProvider(expected.toLowerCase())" in router
    assert "FutureProvider.autoDispose.family<bool, String>" in context
    assert "saved ? expected : null" in router
    assert "Future<bool> contains" in store and "Future<String?> existing" in store
    assert "if (stored != null) return stored.match(fingerprint)" in store
    assert "return (await _read(cartId))?.match(fingerprint)" in store
    assert 'pub const STATUS_CHECKING_OUT: &str = "checking_out"' in rust_cart
    assert 'pub const STATUS_COMPLETED: &str = "completed"' in rust_cart
    assert "if operation.status == CheckoutOperationStatus::Completed.as_str()" in rust_checkout
    assert "load_completed_response" in rust_checkout


def test_storefront_cart_id_defaults_to_secure_tenant_scoped_hydration() -> None:
    context = read("rustok_mobile/apps/rustok_frontend_mobile/lib/wiring/storefront_catalog_wiring.dart")
    host_context = read("rustok_mobile/apps/rustok_frontend_mobile/lib/app_shell/storefront_context.dart")
    store = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/cart_id_store.dart")
    repo = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/graphql_catalog_repository.dart")
    router = read("rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart")

    assert "final storefrontSecureStorageProvider = Provider<SecureValueStore>" in host_context
    assert "storefrontCartStorageKey(runtime.tenantSlug, prefix: _cartStorageKeyPrefix)" in context
    assert "const storefrontCartStorageKeyPrefix = 'rustok.storefront.cart_id'" in store
    assert "SecureStorefrontCartIdStore(storage: ref.watch(storefrontSecureStorageProvider)" in context
    assert "if (_normalizeCartId(runtime.cartIdFilePath) != null)" in context
    assert "storefrontCartIdReadyProvider" in context and "storefrontCartIdReadyProvider" in router
    assert "await store.ready()" in router and "Cart storage is unavailable" in router
    assert "ref.watch(storefrontCartIdReadyProvider).when" in router
    assert "await _cartIdStore.ready()" in repo and "await _readyCartId()" in repo
    assert "await _cartIdStore.clearIfMatches(id)" in repo
    assert "final pending = _cartCreation" in repo
    assert "final existing = (await _readyCartId())?.trim()" in repo
    assert "jsonEncode({'cartId': id})" in store
    assert "if (raw == null)" in store
    assert "await _persist(null)" in store
    assert "if (_value?.toLowerCase() != cartId.toLowerCase()) return" in store
    assert "String? read() => _value" in store
    assert "storage.read(key)" in store and "storage.write(key" in store
    assert "cartIdStore: ref.watch(storefrontCartIdStoreProvider)" in context


def test_storefront_checkout_preserves_proof_on_explicit_rejection_and_ambiguous_errors() -> None:
    checkout = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/checkout.dart")
    adapter = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/graphql_checkout_repository.dart")
    rust_runtime = read("crates/modules/rustok-commerce/src/storefront_staged_checkout_runtime.rs")
    rust_graphql = read("crates/modules/rustok-commerce/src/graphql/mutations/checkout.rs")

    assert "class CheckoutSubmissionFailure" in checkout
    assert "on CheckoutSubmissionFailure catch (failure)" in checkout
    assert "_submissionRejected = !failure.retryable" in checkout
    assert "if (!_submissionRejected) FilledButton" in checkout
    assert "if (transmitted) _unconfirmedInput = input" in checkout
    assert "checkout_reconciliation_required" in checkout
    assert "checkout_compensation_pending" in checkout
    assert "storefrontCheckoutSubmissionFailure(error)" in adapter
    assert "exception.linkException != null || exception.graphqlErrors.isEmpty" in adapter
    assert "final value = extensions?['retryable']" in adapter
    assert "value is! bool" in adapter
    assert "retryable != value" in adapter
    assert 'extensions.set("code", code)' in rust_graphql
    assert 'extensions.set("retryable", retryable)' in rust_graphql
    assert 'Self::TemporarilyUnavailable | Self::CompensationPending' in rust_runtime
    assert 'Self::ReconciliationRequired => "checkout_reconciliation_required"' in rust_runtime
