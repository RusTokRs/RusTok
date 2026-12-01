import 'dart:async';

import 'package:app_graphql/app_graphql.dart';
import 'package:test/test.dart';

void main() {
  group('AuthSessionManager', () {
    test('returns current session when it is not expired', () async {
      final store = InMemoryAuthSessionStore();
      const session = AuthSession(accessToken: 'token');
      await store.write(session);
      final manager = AuthSessionManager(
        store: store,
        refreshTokenService: _NoopRefreshService(),
      );

      final resolved = await manager.readValidSession();

      expect(resolved?.accessToken, 'token');
    });

    test('refreshes expired session and persists refreshed session', () async {
      final store = InMemoryAuthSessionStore();
      final expired = AuthSession(
        accessToken: 'old-token',
        refreshToken: 'refresh',
        expiresAt: DateTime.now().subtract(const Duration(minutes: 1)),
      );
      await store.write(expired);
      final manager = AuthSessionManager(
        store: store,
        refreshTokenService: _StubRefreshService(
          AuthSession(accessToken: 'new-token', refreshToken: 'refresh-2'),
        ),
      );

      final resolved = await manager.readValidSession();
      final persisted = await store.read();

      expect(resolved?.accessToken, 'new-token');
      expect(persisted?.refreshToken, 'refresh-2');
    });

    test('coalesces overlapping reads into one refresh', () async {
      final store = InMemoryAuthSessionStore();
      await store.write(AuthSession(
        accessToken: 'old', refreshToken: 'refresh',
        expiresAt: DateTime.now().subtract(const Duration(minutes: 1)),
      ));
      final service = _PendingRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final first = manager.readValidSession();
      final second = manager.readValidSession();
      await Future<void>.delayed(Duration.zero);
      expect(service.calls, 1);
      const refreshed = AuthSession(accessToken: 'new', refreshToken: 'next');
      service.pending.complete(refreshed);
      expect(await first, same(refreshed));
      expect(await second, same(refreshed));
      expect(await store.read(), same(refreshed));
    });

    test('does not clear credentials on unconfirmed refresh', () async {
      final store = InMemoryAuthSessionStore();
      final expired = AuthSession(
        accessToken: 'old', refreshToken: 'refresh',
        expiresAt: DateTime.now().subtract(const Duration(minutes: 1)),
      );
      await store.write(expired);
      final service = _PendingRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final first = manager.readValidSession();
      final assertion = expectLater(first, throwsA(isA<RefreshUnconfirmed>()));
      service.pending.completeError(const RefreshUnconfirmed());
      await assertion;
      expect(await store.read(), same(expired));
    });

    test('clears session when refresh is definitively rejected', () async {
      final store = InMemoryAuthSessionStore();
      final expired = AuthSession(
        accessToken: 'old-token',
        refreshToken: 'refresh',
        expiresAt: DateTime.now().subtract(const Duration(minutes: 1)),
      );
      await store.write(expired);
      final manager = AuthSessionManager(
        store: store,
        refreshTokenService: _StubRefreshService(null),
      );

      final resolved = await manager.readValidSession();
      final persisted = await store.read();

      expect(resolved, isNull);
      expect(persisted, isNull);
    });
  });
}

class _NoopRefreshService implements RefreshTokenService {
  @override
  Future<AuthSession?> refresh(AuthSession session) async => session;
}

class _StubRefreshService implements RefreshTokenService {
  _StubRefreshService(this._nextSession);

  final AuthSession? _nextSession;

  @override
  Future<AuthSession?> refresh(AuthSession session) async => _nextSession;
}

class _PendingRefreshService implements RefreshTokenService {
  final pending = Completer<AuthSession?>();
  int calls = 0;

  @override
  Future<AuthSession?> refresh(AuthSession session) {
    calls++;
    return pending.future;
  }
}
