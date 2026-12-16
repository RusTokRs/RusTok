import 'dart:io';

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';

import '../app_shell/storefront_context.dart';

/// Host composition for the Catalog-owned storefront transport.
///
/// Catalog owns the documents, the response admission and the cart/checkout
/// stores. The host selects only the shared GraphQL client, the resolved
/// locale and the durable backing store; no Catalog document or response
/// mapping lives in the host application.

const _cartStorageKeyPrefix = String.fromEnvironment(
  'RUSTOK_STOREFRONT_CART_STORAGE_KEY',
  defaultValue: storefrontCartStorageKeyPrefix,
);

final hostStorefrontCatalogRepositoryProvider = Provider<StorefrontCatalogRepository>((ref) {
  final runtime = ref.watch(storefrontRuntimeContextProvider);
  return GraphQlStorefrontCatalogRepository(
    client: ref.watch(storefrontGraphQlClientProvider),
    locale: runtime.locale,
    cartIdStore: ref.watch(storefrontCartIdStoreProvider),
  );
});

final hostStorefrontCheckoutRepositoryProvider = Provider<StorefrontCheckoutRepository>((ref) =>
  GraphQlStorefrontCheckoutRepository(
    client: ref.watch(storefrontGraphQlClientProvider),
    locale: ref.watch(storefrontRuntimeContextProvider).locale));

final storefrontCheckoutAttemptStoreProvider = Provider<CheckoutAttemptStore>((ref) =>
  SecureStorefrontCheckoutAttemptStore(storage: ref.watch(storefrontSecureStorageProvider),
    namespace: 'rustok.mobile.storefront.checkout-attempt:${Uri.encodeComponent(ref.watch(storefrontRuntimeContextProvider).tenantSlug)}'));

final storefrontCheckoutRecoveryProvider = FutureProvider.autoDispose.family<bool, String>((ref, cartId) async {
  final store = ref.watch(storefrontCheckoutAttemptStoreProvider);
  if (store is! CheckoutAttemptRecovery) return false;
  return await (store as CheckoutAttemptRecovery).contains(cartId);
});

/// Explicit host-owned JSON file backing for setups that require a file
/// (documented opt-in); the default host cart store below uses secure storage.
final storefrontCartIdPersistenceProvider = Provider<StorefrontCartIdPersistence>((ref) {
  final runtime = ref.watch(storefrontRuntimeContextProvider);
  final filePath = _normalizeCartId(runtime.cartIdFilePath);
  return filePath == null
      ? InMemoryStorefrontCartIdPersistence(initialCartId: runtime.cartId,
          initialKey: storefrontCartStorageKey(runtime.tenantSlug, prefix: _cartStorageKeyPrefix))
      : FileStorefrontCartIdPersistence(File(filePath), initialCartId: runtime.cartId);
});

final storefrontCartIdStoreProvider = Provider<StorefrontCartIdStore>((ref) {
  final runtime = ref.watch(storefrontRuntimeContextProvider);
  final key = storefrontCartStorageKey(runtime.tenantSlug, prefix: _cartStorageKeyPrefix);
  if (_normalizeCartId(runtime.cartIdFilePath) != null) {
    return DurableStorefrontCartIdStore(persistence: ref.watch(storefrontCartIdPersistenceProvider), key: key);
  }
  return SecureStorefrontCartIdStore(storage: ref.watch(storefrontSecureStorageProvider),
    key: key, initialCartId: runtime.cartId);
});

final storefrontCartIdReadyProvider = FutureProvider<void>((ref) =>
  ref.watch(storefrontCartIdStoreProvider).ready());

String? _normalizeCartId(String? cartId) {
  final trimmed = cartId?.trim();
  return trimmed == null || trimmed.isEmpty ? null : trimmed;
}
