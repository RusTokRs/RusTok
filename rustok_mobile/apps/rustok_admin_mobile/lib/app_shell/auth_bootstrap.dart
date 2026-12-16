import 'package:app_graphql/app_graphql.dart';
import 'package:app_storage/app_storage.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:graphql/client.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';
import 'package:rustok_notifications_mobile/rustok_notifications_mobile.dart';
import 'package:rustok_order_mobile/rustok_order_mobile.dart';

const _defaultServerBaseUrl = String.fromEnvironment(
  'RUSTOK_SERVER_BASE_URL',
  defaultValue: 'http://localhost:8080',
);
const _defaultTenantSlug = String.fromEnvironment(
  'RUSTOK_TENANT_SLUG',
  defaultValue: 'default',
);
const _defaultLocale = String.fromEnvironment(
  'RUSTOK_LOCALE',
  defaultValue: 'en',
);

Uri _serverBaseUri() => Uri.parse(_defaultServerBaseUrl);

final adminSecureStorageProvider = Provider<SecureValueStore>((ref) => FlutterSecureValueStore());

final authSessionStoreProvider = Provider<AuthSessionStore>((ref) => SecureAuthSessionStore(
  storage: ref.watch(adminSecureStorageProvider),
  key: 'rustok.mobile.admin.session:${Uri.encodeComponent(_defaultTenantSlug)}',
));

final refreshClientProvider = Provider<GraphQLClient>((ref) {
  final config = GraphQlClientConfig(
    baseUri: _serverBaseUri(),
    context: GraphQlRequestContext(
      tenantSlug: _defaultTenantSlug,
      locale: _defaultLocale,
    ),
  );
  return const GraphQlClientFactory().createHttpOnly(config);
});

final refreshTokenServiceProvider = Provider<RefreshTokenService>((ref) {
  final client = ref.watch(refreshClientProvider);
  return GraphQlRefreshTokenService(client: client);
});

final authSessionManagerProvider = Provider<AuthSessionManager>((ref) {
  final store = ref.watch(authSessionStoreProvider);
  final refreshService = ref.watch(refreshTokenServiceProvider);
  return AuthSessionManager(store: store, refreshTokenService: refreshService);
});

final authSessionProvider = FutureProvider<AuthSession?>((ref) async {
  final manager = ref.watch(authSessionManagerProvider);
  final session = await manager.readValidSession();
  if (ref.mounted) {
    final timer = scheduleAuthSessionExpiry(session, () { if (ref.mounted) ref.invalidateSelf(); });
    if (timer != null) ref.onDispose(timer.cancel);
  }
  return session;
});

final graphQlConfigProvider = Provider<GraphQlClientConfig>((ref) {
  final session = ref.watch(authSessionProvider).asData?.value;
  return GraphQlClientConfig(
    baseUri: _serverBaseUri(),
    context: GraphQlRequestContext(
      tenantSlug: _defaultTenantSlug,
      locale: _defaultLocale,
      accessToken: session?.accessToken,
    ),
  );
});

final adminAuthRepositoryProvider = Provider<AuthRepository>((ref) =>
  GraphQlAuthRepository(ref.watch(graphQlClientProvider), publicClient: ref.watch(refreshClientProvider)));

final adminOrderRepositoryProvider = Provider<OrderRepository>((ref) => GraphQlOrderRepository(
  client: ref.watch(graphQlClientProvider),
  resolveTenantId: () async {
    final probe = await ref.read(authBootstrapProbeProvider.future);
    final id = probe.tenantId;
    if (!probe.isAuthenticated || id == null || id.trim().isEmpty) {
      throw StateError('An authenticated operator tenant is required.');
    }
    return id;
  },
));

final adminNotificationRepositoryProvider = Provider<NotificationRepository>((ref) =>
  GraphQlNotificationRepository(client: ref.watch(graphQlClientProvider)));

final graphQlClientProvider = Provider<GraphQLClient>((ref) {
  final config = ref.watch(graphQlConfigProvider);
  return const GraphQlClientFactory().create(config);
});

const _bootstrapProbeDocument = r'''
  query BootstrapProbe {
    me {
      id
      email
      permissions
    }
    currentTenant {
      id
      slug
    }
  }
''';

final authBootstrapProbeProvider = FutureProvider<BootstrapProbeResult>((
  ref,
) async {
  final session = await ref.watch(authSessionProvider.future);
  if (session == null) {
    return const BootstrapProbeResult.unauthenticated();
  }

  final client = ref.watch(graphQlClientProvider);
  final manager = ref.read(authSessionManagerProvider);
  final store = ref.read(authSessionStoreProvider);
  var effective = session;
  var recoveredSession = false;
  var result = await _probe(client);
  if (isGraphQlHttpUnauthorized(result.exception)) {
    final recovered = await manager.recoverRejectedSession(session);
    if (recovered == null) {
      if (ref.mounted) ref.invalidate(authSessionProvider);
      return const BootstrapProbeResult.unauthenticated();
    }
    effective = recovered;
    recoveredSession = true;
    result = await _probe(client, accessToken: recovered.accessToken);
  }
  if (result.hasException) {
    final failure = authFailure(result.exception);
    if (failure?.kind == AuthFailureKind.unauthenticated || isGraphQlHttpUnauthorized(result.exception)) {
      final cleared = await store.clearIfCurrentSession(effective);
      if (ref.mounted && (cleared || (await store.read()) != null)) ref.invalidate(authSessionProvider);
      return const BootstrapProbeResult.unauthenticated();
    }
    if (recoveredSession && ref.mounted) ref.invalidate(authSessionProvider);
    throw failure ?? result.exception!;
  }

  if (recoveredSession && ref.mounted) ref.invalidate(authSessionProvider);
  final payload = result.data ?? const <String, dynamic>{};
  final userEmail = _readStringField(
    payload,
    objectField: 'me',
    scalarField: 'email',
  );
  final tenantSlug = _readStringField(
    payload,
    objectField: 'currentTenant',
    scalarField: 'slug',
  );
  final tenantId = _readStringField(payload, objectField: 'currentTenant', scalarField: 'id');
  final userId = _readStringField(payload, objectField: 'me', scalarField: 'id');
  if (userId == null || userId.trim().isEmpty || userEmail == null || userEmail.trim().isEmpty ||
      tenantSlug == null || tenantSlug.trim().isEmpty || tenantId == null || tenantId.trim().isEmpty) {
    throw const FormatException('Bootstrap probe payload is missing required me/currentTenant fields.');
  }

  return BootstrapProbeResult.authenticated(
    userEmail: userEmail,
    tenantSlug: tenantSlug,
    tenantId: tenantId,
    grantedPermissions: _readStringListField(
      payload,
      objectField: 'me',
      listField: 'permissions',
    ),
  );
});

Future<QueryResult<Object?>> _probe(GraphQLClient client, {String? accessToken}) => client.query<Object?>(
  QueryOptions<Object?>(document: gql(_bootstrapProbeDocument), fetchPolicy: FetchPolicy.networkOnly,
    context: accessToken == null ? const Context() : graphQlBearerContext(accessToken)),
);

List<String> _readStringListField(
  Map<String, dynamic> payload, {
  required String objectField,
  required String listField,
}) {
  final nested = payload[objectField];
  if (nested is! Map<String, dynamic>) throw const FormatException('Bootstrap payload is invalid');
  final values = nested[listField];
  if (values is! List || !values.every((value) => value is String)) {
    throw const FormatException('Bootstrap permissions are invalid');
  }
  return List.unmodifiable(values.cast<String>());
}

String? _readStringField(
  Map<String, dynamic> payload, {
  required String objectField,
  required String scalarField,
}) {
  final nested = payload[objectField];
  if (nested is! Map<String, dynamic>) {
    return null;
  }
  final scalar = nested[scalarField];
  return scalar is String ? scalar : null;
}

class BootstrapProbeResult {
  const BootstrapProbeResult._({
    required this.isAuthenticated,
    this.userEmail,
    this.tenantSlug,
    this.tenantId,
    this.grantedPermissions = const <String>[],
  });

  const BootstrapProbeResult.unauthenticated()
    : this._(isAuthenticated: false);

  const BootstrapProbeResult.authenticated({
    String? userEmail,
    String? tenantSlug,
    String? tenantId,
    List<String> grantedPermissions = const <String>[],
  }) : this._(
         isAuthenticated: true,
         userEmail: userEmail,
         tenantSlug: tenantSlug,
         tenantId: tenantId,
         grantedPermissions: grantedPermissions,
       );

  final bool isAuthenticated;
  final String? userEmail;
  final String? tenantSlug;
  final String? tenantId;
  final List<String> grantedPermissions;

  bool hasPermission(String permission) {
    return grantedPermissions.contains(permission);
  }
}
