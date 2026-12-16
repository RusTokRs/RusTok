import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:app_graphql/app_graphql.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:graphql/client.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';
import 'package:rustok_blog_mobile/rustok_blog_mobile.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';
import 'package:rustok_forum_mobile/rustok_forum_mobile.dart';
import 'package:rustok_notifications_mobile/rustok_notifications_mobile.dart';
import 'package:rustok_order_mobile/rustok_order_mobile.dart';
import 'package:rustok_pages_mobile/rustok_pages_mobile.dart';
import 'package:rustok_pricing_mobile/rustok_pricing_mobile.dart';
import 'package:rustok_profiles_mobile/rustok_profiles_mobile.dart';
import 'package:rustok_search_mobile/rustok_search_mobile.dart';

import '../data/storefront_checkout_attempt_store.dart';

const _defaultServerBaseUrl = String.fromEnvironment(
  'RUSTOK_STOREFRONT_SERVER_BASE_URL',
  defaultValue: 'http://localhost:8080',
);
const _defaultTenantSlug = String.fromEnvironment(
  'RUSTOK_STOREFRONT_TENANT_SLUG',
  defaultValue: 'default',
);
const _defaultLocale = String.fromEnvironment(
  'RUSTOK_STOREFRONT_LOCALE',
  defaultValue: 'en',
);
const _defaultTenantId = String.fromEnvironment(
  'RUSTOK_STOREFRONT_TENANT_ID',
  defaultValue: '',
);
const _defaultCartId = String.fromEnvironment(
  'RUSTOK_STOREFRONT_CART_ID',
  defaultValue: '',
);
const _defaultCartIdFile = String.fromEnvironment(
  'RUSTOK_STOREFRONT_CART_ID_FILE',
  defaultValue: '',
);
const _cartStorageKey = String.fromEnvironment(
  'RUSTOK_STOREFRONT_CART_STORAGE_KEY',
  defaultValue: 'rustok.storefront.cart_id',
);

Uri _serverBaseUri(String serverBaseUrl) => Uri.parse(serverBaseUrl);

final storefrontRuntimeContextProvider = Provider<StorefrontRuntimeContext>((
  ref,
) {
  return StorefrontRuntimeContext(
    serverBaseUrl: _defaultServerBaseUrl,
    tenantSlug: _defaultTenantSlug,
    tenantId: _defaultTenantId.isEmpty ? null : _defaultTenantId,
    locale: _defaultLocale,
    cartId: _defaultCartId.isEmpty ? null : _defaultCartId,
    cartIdFilePath: _defaultCartIdFile.isEmpty ? null : _defaultCartIdFile,
  );
});

final storefrontGraphQlConfigProvider = Provider<GraphQlClientConfig>((ref) {
  final runtime = ref.watch(storefrontRuntimeContextProvider);
  return GraphQlClientConfig(
    baseUri: _serverBaseUri(runtime.serverBaseUrl),
    context: GraphQlRequestContext(
      tenantSlug: runtime.tenantSlug,
      locale: runtime.locale,
      accessToken: ref.watch(storefrontSessionProvider).asData?.value?.accessToken,
    ),
  );
});

final storefrontGraphQlClientProvider = Provider<GraphQLClient>((ref) {
  final config = ref.watch(storefrontGraphQlConfigProvider);
  return const GraphQlClientFactory().create(config);
});

final storefrontSecureStorageProvider = Provider<SecureSessionStorage>((ref) => FlutterSecureSessionStorage());

final storefrontAuthSessionStoreProvider = Provider<AuthSessionStore>((ref) =>
  SecureAuthSessionStore(storage: ref.watch(storefrontSecureStorageProvider),
    key: 'rustok.mobile.storefront.session:${Uri.encodeComponent(ref.watch(storefrontRuntimeContextProvider).tenantSlug)}'));

final storefrontRefreshClientProvider = Provider<GraphQLClient>((ref) {
  final runtime = ref.watch(storefrontRuntimeContextProvider);
  return const GraphQlClientFactory().createHttpOnly(GraphQlClientConfig(
    baseUri: _serverBaseUri(runtime.serverBaseUrl),
    context: GraphQlRequestContext(tenantSlug: runtime.tenantSlug, locale: runtime.locale),
  ));
});

final storefrontSessionManagerProvider = Provider<AuthSessionManager>((ref) => AuthSessionManager(
  store: ref.watch(storefrontAuthSessionStoreProvider),
  refreshTokenService: GraphQlRefreshTokenService(client: ref.watch(storefrontRefreshClientProvider)),
));

final storefrontSessionProvider = FutureProvider<AuthSession?>((ref) async {
  final manager = ref.watch(storefrontSessionManagerProvider);
  final session = await manager.readValidSession();
  if (ref.mounted) {
    final timer = scheduleAuthSessionExpiry(session, () { if (ref.mounted) ref.invalidateSelf(); });
    if (timer != null) ref.onDispose(timer.cancel);
  }
  return session;
});

final storefrontAuthRepositoryProvider = Provider<AuthRepository>((ref) =>
  GraphQlAuthRepository(ref.watch(storefrontGraphQlClientProvider), publicClient: ref.watch(storefrontRefreshClientProvider)));

final storefrontCheckoutAttemptStoreProvider = Provider<CheckoutAttemptStore>((ref) =>
  SecureStorefrontCheckoutAttemptStore(storage: ref.watch(storefrontSecureStorageProvider),
    namespace: 'rustok.mobile.storefront.checkout-attempt:${Uri.encodeComponent(ref.watch(storefrontRuntimeContextProvider).tenantSlug)}'));

final storefrontCheckoutRecoveryProvider = FutureProvider.autoDispose.family<bool, String>((ref, cartId) async {
  final store = ref.watch(storefrontCheckoutAttemptStoreProvider);
  if (store is! CheckoutAttemptRecovery) return false;
  return await (store as CheckoutAttemptRecovery).contains(cartId);
});

final storefrontAccountEmailProvider = FutureProvider<String?>((ref) async {
  final session = await ref.watch(storefrontSessionProvider.future);
  if (session == null) return null;
  final repository = ref.watch(storefrontAuthRepositoryProvider);
  final manager = ref.read(storefrontSessionManagerProvider);
  final store = ref.read(storefrontAuthSessionStoreProvider);
  try {
    return await repository.currentEmail();
  } catch (error) {
    if (isGraphQlHttpUnauthorized(error)) {
      final recovered = await manager.recoverRejectedSession(session);
      if (recovered == null) {
        if (ref.mounted) ref.invalidate(storefrontSessionProvider);
        return null;
      }
      try {
        final email = await repository.currentEmail(accessToken: recovered.accessToken);
        if (ref.mounted) ref.invalidate(storefrontSessionProvider);
        return email;
      } catch (retryError) {
        if (authFailure(retryError)?.kind != AuthFailureKind.unauthenticated && !isGraphQlHttpUnauthorized(retryError)) {
          if (ref.mounted) ref.invalidate(storefrontSessionProvider);
          rethrow;
        }
        final cleared = await store.clearIfCurrentSession(recovered);
        if (ref.mounted && (cleared || (await store.read()) != null)) ref.invalidate(storefrontSessionProvider);
        return null;
      }
    }
    if (authFailure(error)?.kind != AuthFailureKind.unauthenticated) rethrow;
    final cleared = await store.clearIfCurrentSession(session);
    if (ref.mounted && (cleared || (await store.read()) != null)) ref.invalidate(storefrontSessionProvider);
    return null;
  }
});

const storefrontCurrentTenantQuery = r'''
query MobileStorefrontTenant { currentTenant { id slug } }
''';

final storefrontTenantIdProvider = FutureProvider<String>((ref) async {
  final runtime = ref.watch(storefrontRuntimeContextProvider);
  if (runtime.tenantId != null && runtime.tenantId!.trim().isNotEmpty) return runtime.tenantId!;
  final result = await ref.watch(storefrontGraphQlClientProvider).query(QueryOptions(
    document: gql(storefrontCurrentTenantQuery), fetchPolicy: FetchPolicy.networkOnly));
  if (result.hasException) throw result.exception!;
  final tenant = result.data?['currentTenant'];
  if (tenant is! Map<String, dynamic> || tenant['id'] is! String ||
      (tenant['id'] as String).trim().isEmpty || tenant['slug'] != runtime.tenantSlug) {
    throw const FormatException('Storefront tenant could not be confirmed');
  }
  return tenant['id'] as String;
});

final storefrontBlogRepositoryProvider = Provider<BlogRepository>((ref) => GraphQlBlogRepository(
  client: ref.watch(storefrontGraphQlClientProvider),
  locale: ref.watch(storefrontRuntimeContextProvider).locale,
  resolveTenantId: () => ref.read(storefrontTenantIdProvider.future),
));

final storefrontPagesRepositoryProvider = Provider<PagesRepository>((ref) => GraphQlPagesRepository(
  client: ref.watch(storefrontGraphQlClientProvider),
  locale: ref.watch(storefrontRuntimeContextProvider).locale,
  resolveTenantId: () => ref.read(storefrontTenantIdProvider.future),
));

final storefrontSearchRepositoryProvider = Provider<SearchRepository>((ref) => GraphQlSearchRepository(
  client: ref.watch(storefrontGraphQlClientProvider),
  locale: ref.watch(storefrontRuntimeContextProvider).locale,
));

final storefrontOrderRepositoryProvider = Provider<OrderRepository>((ref) => GraphQlOrderRepository(
  client: ref.watch(storefrontGraphQlClientProvider),
));

final storefrontNotificationRepositoryProvider = Provider<NotificationRepository>((ref) =>
  GraphQlNotificationRepository(client: ref.watch(storefrontGraphQlClientProvider)));

final storefrontProfilesRepositoryProvider = Provider<ProfilesRepository>((ref) =>
  GraphQlProfilesRepository(
    client: ref.watch(storefrontGraphQlClientProvider),
    locale: ref.watch(storefrontRuntimeContextProvider).locale,
  ));

final storefrontPricingRepositoryProvider = Provider<PricingRepository>((ref) =>
  GraphQlPricingRepository(
    client: ref.watch(storefrontGraphQlClientProvider),
    locale: ref.watch(storefrontRuntimeContextProvider).locale,
  ));

final storefrontForumRepositoryProvider = Provider<ForumRepository>((ref) =>
  GraphQlForumRepository(
    client: ref.watch(storefrontGraphQlClientProvider),
    locale: ref.watch(storefrontRuntimeContextProvider).locale,
  ));

// Legacy synchronous adapter for explicit file-backed setups and callers that
// override it; the default host cart store below uses secure storage instead.
final storefrontCartIdPersistenceProvider = Provider<StorefrontCartIdPersistence>((ref) {
  final runtime = ref.watch(storefrontRuntimeContextProvider);
  final filePath = _normalizeCartId(runtime.cartIdFilePath);
  return filePath == null
      ? InMemoryStorefrontCartIdPersistence(initialCartId: runtime.cartId,
          initialKey: storefrontCartStorageKey(runtime.tenantSlug))
      : FileStorefrontCartIdPersistence(File(filePath), initialCartId: runtime.cartId);
});

String storefrontCartStorageKey(String tenantSlug) => '$_cartStorageKey:${Uri.encodeComponent(tenantSlug)}';

final storefrontCartIdStoreProvider = Provider<StorefrontCartIdStore>((ref) {
  final runtime = ref.watch(storefrontRuntimeContextProvider);
  final key = storefrontCartStorageKey(runtime.tenantSlug);
  if (_normalizeCartId(runtime.cartIdFilePath) != null) {
    return DurableStorefrontCartIdStore(persistence: ref.watch(storefrontCartIdPersistenceProvider), key: key);
  }
  return SecureStorefrontCartIdStore(storage: ref.watch(storefrontSecureStorageProvider),
    key: key, initialCartId: runtime.cartId);
});

final storefrontCartIdReadyProvider = FutureProvider<void>((ref) =>
  ref.watch(storefrontCartIdStoreProvider).ready());

abstract interface class StorefrontCartIdStore {
  /// Synchronous cache; await readiness before interpreting a missing value.
  String? read();
  FutureOr<void> write(String? cartId);
  FutureOr<void> clear();
}

abstract interface class StorefrontCartIdStoreHydration {
  Future<void> ready();
}

abstract interface class StorefrontCartIdStoreConditionalClear {
  Future<void> clearIfMatches(String cartId);
}

extension StorefrontCartIdStoreReadiness on StorefrontCartIdStore {
  Future<void> ready() {
    final store = this;
    return store is StorefrontCartIdStoreHydration ? (store as StorefrontCartIdStoreHydration).ready() : Future<void>.value();
  }

  Future<void> clearIfMatches(String cartId) async {
    final store = this;
    if (store is StorefrontCartIdStoreConditionalClear) {
      await (store as StorefrontCartIdStoreConditionalClear).clearIfMatches(cartId);
      return;
    }
    await ready();
    if (read()?.toLowerCase() == cartId.toLowerCase()) await clear();
  }
}

abstract interface class StorefrontCartIdPersistence {
  String? readCartId(String key);
  void writeCartId(String key, String cartId);
  void removeCartId(String key);
}

class DurableStorefrontCartIdStore implements StorefrontCartIdStore, StorefrontCartIdStoreHydration, StorefrontCartIdStoreConditionalClear {
  DurableStorefrontCartIdStore({
    required StorefrontCartIdPersistence persistence,
    required String key,
  })  : _persistence = persistence,
        _key = key;

  final StorefrontCartIdPersistence _persistence;
  final String _key;

  @override
  Future<void> ready() async { read(); }

  @override
  String? read() => _normalizeCartId(_persistence.readCartId(_key));

  @override
  Future<void> write(String? cartId) async {
    final normalized = _normalizeCartId(cartId);
    if (normalized == null) {
      await clear();
      return;
    }
    _persistence.writeCartId(_key, normalized);
  }

  @override
  Future<void> clear() async {
    _persistence.removeCartId(_key);
  }

  @override
  Future<void> clearIfMatches(String cartId) async {
    if (read()?.toLowerCase() == cartId.toLowerCase()) await clear();
  }
}

/// Secure, tenant-scoped cart reference. Await ready before trusting persisted
/// state; writes are serialized and a tombstone prevents reseeding.
class SecureStorefrontCartIdStore implements StorefrontCartIdStore, StorefrontCartIdStoreHydration, StorefrontCartIdStoreConditionalClear {
  SecureStorefrontCartIdStore({required this.storage, required this.key, String? initialCartId})
    : _initialCartId = _normalizeCartId(initialCartId);

  final SecureSessionStorage storage;
  final String key;
  final String? _initialCartId;
  Future<void>? _initialization;
  Future<void> _tail = Future<void>.value();
  String? _value;

  Future<T> _serial<T>(Future<T> Function() operation) {
    final result = _tail.then((_) => operation());
    _tail = result.then<void>((_) {}, onError: (Object _, StackTrace __) {});
    return result;
  }

  Future<void> _hydrate() {
    final pending = _initialization;
    if (pending != null) return pending;
    final future = _read();
    _initialization = future;
    future.then<void>((_) {}, onError: (Object _, StackTrace __) {
      if (identical(_initialization, future)) _initialization = null;
    });
    return future;
  }

  Future<void> _read() async {
    final String? raw;
    try { raw = await storage.read(key); }
    catch (_) { throw StateError('Cart storage is unavailable'); }
    if (raw == null) {
      if (_initialCartId != null) await _persist(_initialCartId);
      _value = _initialCartId;
    } else {
      final Object? data;
      try { data = jsonDecode(raw); }
      catch (_) { throw const FormatException('Stored cart reference is invalid'); }
      if (data is! Map<String, dynamic> || !data.containsKey('cartId')) {
        throw const FormatException('Stored cart reference is invalid');
      }
      final id = data['cartId'];
      if (id != null && (id is! String || _normalizeCartId(id) == null)) {
        throw const FormatException('Stored cart reference is invalid');
      }
      _value = id == null ? null : _normalizeCartId(id as String);
    }
  }

  Future<void> _persist(String? id) async {
    try { await storage.write(key, jsonEncode({'cartId': id})); }
    catch (_) { throw StateError('Cart storage is unavailable'); }
  }

  @override
  Future<void> ready() async { await _hydrate(); await _tail; }

  @override
  String? read() => _value;

  @override
  Future<void> write(String? cartId) => _serial(() async {
    await _hydrate();
    final normalized = _normalizeCartId(cartId);
    await _persist(normalized);
    _value = normalized;
  });

  @override
  Future<void> clear() => write(null);

  @override
  Future<void> clearIfMatches(String cartId) => _serial(() async {
    await _hydrate();
    if (_value?.toLowerCase() != cartId.toLowerCase()) return;
    await _persist(null);
    _value = null;
  });
}

class InMemoryStorefrontCartIdPersistence implements StorefrontCartIdPersistence {
  InMemoryStorefrontCartIdPersistence({
    String? initialCartId,
    String initialKey = _cartStorageKey,
  }) {
    final normalized = _normalizeCartId(initialCartId);
    if (normalized != null) {
      _values[initialKey] = normalized;
    }
  }

  final Map<String, String> _values = <String, String>{};

  @override
  String? readCartId(String key) => _values[key];

  @override
  void writeCartId(String key, String cartId) {
    _values[key] = cartId;
  }

  @override
  void removeCartId(String key) {
    _values.remove(key);
  }
}

class FileStorefrontCartIdPersistence implements StorefrontCartIdPersistence {
  FileStorefrontCartIdPersistence(
    this.file, {
    String? initialCartId,
  }) : _initialCartId = _normalizeCartId(initialCartId);

  final File file;
  final String? _initialCartId;
  bool _initialSeeded = false;

  @override
  String? readCartId(String key) {
    final values = _readValues();
    if (values.containsKey(key)) return _normalizeCartId(values[key]);
    if (_initialCartId != null && !_initialSeeded) {
      writeCartId(key, _initialCartId);
      return _initialCartId;
    }
    return null;
  }

  @override
  void writeCartId(String key, String cartId) {
    _initialSeeded = true;
    final values = _readValues()..[key] = cartId;
    _writeValues(values);
  }

  @override
  void removeCartId(String key) {
    _initialSeeded = true;
    final values = _readValues()..[key] = '';
    _writeValues(values);
  }

  Map<String, String> _readValues() {
    if (!file.existsSync()) {
      return <String, String>{};
    }

    try {
      final decoded = jsonDecode(file.readAsStringSync());
      if (decoded is Map<String, dynamic>) {
        return decoded.map(
          (key, value) => MapEntry(key, value is String ? value : '$value'),
        );
      }
    } on FormatException {
      return <String, String>{};
    } on FileSystemException {
      return <String, String>{};
    }

    return <String, String>{};
  }

  void _writeValues(Map<String, String> values) {
    file.parent.createSync(recursive: true);
    file.writeAsStringSync(jsonEncode(values));
  }
}

String? _normalizeCartId(String? cartId) {
  final trimmed = cartId?.trim();
  return trimmed == null || trimmed.isEmpty ? null : trimmed;
}

class StorefrontRuntimeContext {
  const StorefrontRuntimeContext({
    required this.serverBaseUrl,
    required this.tenantSlug,
    this.tenantId,
    required this.locale,
    this.cartId,
    this.cartIdFilePath,
  });

  final String serverBaseUrl;
  final String tenantSlug;
  final String? tenantId;
  final String locale;
  final String? cartId;
  final String? cartIdFilePath;
}
