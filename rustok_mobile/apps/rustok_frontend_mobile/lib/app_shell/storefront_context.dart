import 'package:app_graphql/app_graphql.dart';
import 'package:app_storage/app_storage.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:graphql/client.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';
import 'package:rustok_blog_mobile/rustok_blog_mobile.dart';
import 'package:rustok_forum_mobile/rustok_forum_mobile.dart';
import 'package:rustok_notifications_mobile/rustok_notifications_mobile.dart';
import 'package:rustok_order_mobile/rustok_order_mobile.dart';
import 'package:rustok_pages_mobile/rustok_pages_mobile.dart';
import 'package:rustok_pricing_mobile/rustok_pricing_mobile.dart';
import 'package:rustok_profiles_mobile/rustok_profiles_mobile.dart';
import 'package:rustok_search_mobile/rustok_search_mobile.dart';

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

final storefrontSecureStorageProvider = Provider<SecureValueStore>((ref) => FlutterSecureValueStore());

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
