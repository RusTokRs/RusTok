import 'dart:async';

import 'package:app_graphql/app_graphql.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:graphql/client.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';
import 'package:rustok_admin_mobile/app_shell/auth_bootstrap.dart';

void main() {
  GraphQLClient clientWithResult(QueryResult<Object?> result) {
    final link = Link.function((request, [forward]) {
      return Stream.value(
        Response(
          data: result.data,
          errors: result.exception?.graphqlErrors,
          response: result.data ?? const <String, dynamic>{},
        ),
      );
    });
    return GraphQLClient(cache: GraphQLCache(), link: link);
  }

  test('returns unauthenticated when there is no valid session', () async {
    final container = ProviderContainer(
      overrides: [
        authSessionProvider.overrideWith((ref) async => null),
      ],
    );
    addTearDown(container.dispose);

    final value = await container.read(authBootstrapProbeProvider.future);

    expect(value.isAuthenticated, isFalse);
    expect(value.userEmail, isNull);
    expect(value.tenantSlug, isNull);
  });

  test('returns authenticated payload when probe succeeds', () async {
    final queryResult = QueryResult<Object?>(
      options: QueryOptions(document: gql('query BootstrapProbe { me { email } currentTenant { slug } }')),
      source: QueryResultSource.network,
      data: {
        '__typename': 'Query',
        'me': {
          '__typename': 'User',
          'id': 'operator-1',
          'email': 'operator@example.com',
          'permissions': ['orders:list'],
        },
        'currentTenant': {
          '__typename': 'Tenant',
          'id': 'tenant-1',
          'slug': 'tenant-main',
        },
      },
    );

    final container = ProviderContainer(
      overrides: [
        authSessionProvider.overrideWith(
          (ref) async => const AuthSession(
            accessToken: 'token',
            refreshToken: 'refresh',
            expiresAt: null,
          ),
        ),
        graphQlClientProvider.overrideWithValue(clientWithResult(queryResult)),
      ],
    );
    addTearDown(container.dispose);

    final value = await container.read(authBootstrapProbeProvider.future);

    expect(value.isAuthenticated, isTrue);
    expect(value.userEmail, 'operator@example.com');
    expect(value.tenantSlug, 'tenant-main');
    expect(value.tenantId, 'tenant-1');
    expect(value.grantedPermissions, ['orders:list']);
    expect(value.hasPermission('orders:list'), isTrue);
  });

  test('throws when probe query returns GraphQL exception', () async {
    final queryResult = QueryResult<Object?>(
      options: QueryOptions(document: gql('query BootstrapProbe { me { email } }')),
      source: QueryResultSource.network,
      exception: OperationException(graphqlErrors: [GraphQLError(message: 'boom')]),
    );

    final container = ProviderContainer(
      overrides: [
        authSessionProvider.overrideWith(
          (ref) async => const AuthSession(
            accessToken: 'token',
            refreshToken: 'refresh',
            expiresAt: null,
          ),
        ),
        graphQlClientProvider.overrideWithValue(clientWithResult(queryResult)),
      ],
    );
    addTearDown(container.dispose);

    container.listen(authBootstrapProbeProvider, (_, __) {});
    await Future<void>.delayed(Duration.zero);

    expect(
      container.read(authBootstrapProbeProvider).error,
      isA<OperationException>(),
    );
  });

  test('explicit unauthenticated bootstrap clears only the rejected session', () async {
    final store = InMemoryAuthSessionStore();
    const old = AuthSession(accessToken: 'old', refreshToken: 'old-refresh');
    await store.write(old);
    final error = QueryResult<Object?>(
      options: QueryOptions(document: gql('query BootstrapProbe { me { email } }')),
      source: QueryResultSource.network,
      exception: OperationException(graphqlErrors: [GraphQLError(message: 'denied', extensions: {'code': 'UNAUTHENTICATED'})]),
    );
    final container = ProviderContainer(overrides: [
      authSessionStoreProvider.overrideWithValue(store),
      authSessionProvider.overrideWith((ref) async => store.read()),
      graphQlClientProvider.overrideWithValue(clientWithResult(error)),
    ]);
    addTearDown(container.dispose);
    expect((await container.read(authBootstrapProbeProvider.future)).isAuthenticated, isFalse);
    expect(await store.read(), isNull);
  });

  test('mixed bootstrap errors retain the session and remain retryable', () async {
    final store = InMemoryAuthSessionStore();
    const old = AuthSession(accessToken: 'old', refreshToken: 'old-refresh');
    await store.write(old);
    final error = QueryResult<Object?>(
      options: QueryOptions(document: gql('query BootstrapProbe { me { email } }')),
      source: QueryResultSource.network,
      exception: OperationException(graphqlErrors: [
        GraphQLError(message: 'denied', extensions: {'code': 'UNAUTHENTICATED'}),
        GraphQLError(message: 'failure', extensions: {'code': 'INTERNAL_ERROR'}),
      ]),
    );
    final container = ProviderContainer(overrides: [
      authSessionStoreProvider.overrideWithValue(store),
      authSessionProvider.overrideWith((ref) async => store.read()),
      graphQlClientProvider.overrideWithValue(clientWithResult(error)),
    ]);
    addTearDown(container.dispose);
    await expectLater(container.read(authBootstrapProbeProvider.future), throwsA(isA<OperationException>()));
    expect(await store.read(), same(old));
  });

  test('the session provider rechecks access at expiry while the host is open', () async {
    final manager = _ExpiryManager();
    final container = ProviderContainer(overrides: [authSessionManagerProvider.overrideWithValue(manager)]);
    addTearDown(container.dispose);
    container.listen(authSessionProvider, (_, __) {});
    final first = await container.read(authSessionProvider.future);
    expect(first?.accessToken, 'old');
    await manager.rechecked.future.timeout(const Duration(seconds: 3));
    final second = await container.read(authSessionProvider.future);
    expect(second?.accessToken, 'new');
    expect(manager.calls, 2);
  });

  test('HTTP 401 refreshes a current bearer and retries the probe once', () async {
    final store = InMemoryAuthSessionStore();
    final old = AuthSession(accessToken: 'old', refreshToken: 'refresh', expiresAt: DateTime.now().add(const Duration(hours: 1)));
    const recovered = AuthSession(accessToken: 'new', refreshToken: 'successor');
    await store.write(old);
    final service = _RefreshService(recovered);
    final manager = AuthSessionManager(store: store, refreshTokenService: service);
    final headers = <String?>[];
    final client = GraphQLClient(cache: GraphQLCache(), link: Link.function((request, [forward]) {
      headers.add(request.context.entry<HttpLinkHeaders>()?.headers['Authorization']);
      if (headers.length == 1) return Stream<Response>.error(const ServerException(statusCode: 401));
      return Stream.value(const Response(data: {
        'me': {'id': 'operator', 'email': 'operator@example.com', 'permissions': <String>[]},
        'currentTenant': {'id': 'tenant', 'slug': 'default'},
      }, response: {}));
    }));
    final container = ProviderContainer(overrides: [
      authSessionStoreProvider.overrideWithValue(store), authSessionManagerProvider.overrideWithValue(manager),
      authSessionProvider.overrideWith((ref) async => store.read()), graphQlClientProvider.overrideWithValue(client),
    ]);
    addTearDown(container.dispose);
    final result = await container.read(authBootstrapProbeProvider.future);
    expect(result.isAuthenticated, isTrue);
    expect(service.calls, 1);
    expect(headers, contains('Bearer new'));
    expect(await store.read(), same(recovered));
  });

  test('unconfirmed HTTP 401 recovery preserves the session and surfaces recovery', () async {
    final store = InMemoryAuthSessionStore();
    final old = AuthSession(accessToken: 'old', refreshToken: 'refresh', expiresAt: DateTime.now().add(const Duration(hours: 1)));
    await store.write(old);
    final service = _RefreshService(null)..error = const RefreshUnconfirmed();
    final manager = AuthSessionManager(store: store, refreshTokenService: service);
    var calls = 0;
    final client = GraphQLClient(cache: GraphQLCache(), link: Link.function((request, [forward]) {
      calls++; return Stream<Response>.error(const ServerException(statusCode: 401));
    }));
    final container = ProviderContainer(overrides: [
      authSessionStoreProvider.overrideWithValue(store), authSessionManagerProvider.overrideWithValue(manager),
      authSessionProvider.overrideWith((ref) async => store.read()), graphQlClientProvider.overrideWithValue(client),
    ]);
    addTearDown(container.dispose);
    await expectLater(container.read(authBootstrapProbeProvider.future), throwsA(isA<RefreshUnconfirmed>()));
    expect(calls, 1);
    expect(service.calls, 1);
    expect(await store.read(), same(old));
  });

  test('throws when probe payload is missing required fields', () async {
    final queryResult = QueryResult<Object?>(
      options: QueryOptions(document: gql('query BootstrapProbe { me { id } }')),
      source: QueryResultSource.network,
      data: {
        '__typename': 'Query',
        'me': {
          '__typename': 'User',
          'id': '1',
          'email': null,
          'permissions': <String>[],
        },
        'currentTenant': {
          '__typename': 'Tenant',
          'id': 'tenant-1',
          'slug': null,
        },
      },
    );

    final container = ProviderContainer(
      overrides: [
        authSessionProvider.overrideWith(
          (ref) async => const AuthSession(
            accessToken: 'token',
            refreshToken: 'refresh',
            expiresAt: null,
          ),
        ),
        graphQlClientProvider.overrideWithValue(clientWithResult(queryResult)),
      ],
    );
    addTearDown(container.dispose);

    container.listen(authBootstrapProbeProvider, (_, __) {});
    await Future<void>.delayed(Duration.zero);

    expect(
      container.read(authBootstrapProbeProvider).error,
      isA<FormatException>(),
    );
  });
}

class _RefreshService implements RefreshTokenService {
  _RefreshService(this.result);
  final AuthSession? result;
  Object? error;
  int calls = 0;
  @override
  Future<AuthSession?> refresh(AuthSession session) async { calls++; if (error != null) throw error!; return result; }
}

class _ExpiryManager extends AuthSessionManager {
  _ExpiryManager() : super(store: InMemoryAuthSessionStore(), refreshTokenService: _RefreshService(null));
  int calls = 0;
  final rechecked = Completer<void>();
  @override
  Future<AuthSession?> readValidSession() async {
    calls++;
    if (calls == 1) return AuthSession(accessToken: 'old', expiresAt: DateTime.now().add(const Duration(milliseconds: 150)));
    if (!rechecked.isCompleted) rechecked.complete();
    return const AuthSession(accessToken: 'new');
  }
}
