import 'dart:async';

import 'package:app_graphql/app_graphql.dart';
import 'package:test/test.dart';

import 'support/direct_access.dart';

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
      final assertion = expectLater(first, throwsA(isA<RefreshUnconfirmed>().having((error) => error.session, 'session', same(expired))));
      service.pending.completeError(const RefreshUnconfirmed());
      await assertion;
      expect(await store.read(), same(expired));
    });

    test('unconfirmed recovery identity always matches the attempted session', () async {
      final store = InMemoryAuthSessionStore();
      final expired = _expiredSession();
      await store.write(expired);
      final service = _PendingRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final result = manager.readValidSession();
      final assertion = expectLater(result, throwsA(isA<RefreshUnconfirmed>().having((error) => error.session, 'session', same(expired))));
      await Future<void>.delayed(Duration.zero);
      service.pending.completeError(const RefreshUnconfirmed(AuthSession(accessToken: 'different')));
      await assertion;
      expect(await store.read(), same(expired));
    });

    test('late successful refresh cannot restore a locally cleared session', () async {
      final store = InMemoryAuthSessionStore();
      await store.write(_expiredSession());
      final service = _PendingRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final result = manager.readValidSession();
      final assertion = expectLater(result, throwsA(isA<AuthSessionSuperseded>()));
      await Future<void>.delayed(Duration.zero);
      expect(service.calls, 1);
      await store.clear();
      service.pending.complete(const AuthSession(accessToken: 'late', refreshToken: 'late-refresh'));
      await assertion;
      expect(await store.read(), isNull);
    });

    test('late rejection cannot clear a new login', () async {
      final store = InMemoryAuthSessionStore();
      await store.write(_expiredSession());
      final service = _PendingRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final result = manager.readValidSession();
      final assertion = expectLater(result, throwsA(isA<AuthSessionSuperseded>()));
      await Future<void>.delayed(Duration.zero);
      const replacement = AuthSession(accessToken: 'new-login', refreshToken: 'new-login-refresh');
      await store.write(replacement);
      service.pending.complete(null);
      await assertion;
      expect(await store.read(), same(replacement));
      expect(await manager.readValidSession(), same(replacement));
    });

    test('clear and reinsert of the same session does not revive an old claim', () async {
      final store = InMemoryAuthSessionStore();
      final original = _expiredSession();
      await store.write(original);
      final service = _PendingRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final result = manager.readValidSession();
      final assertion = expectLater(result, throwsA(isA<AuthSessionSuperseded>()));
      await Future<void>.delayed(Duration.zero);
      await store.clear();
      await store.write(original);
      service.pending.complete(const AuthSession(accessToken: 'late'));
      await assertion;
      expect(await store.read(), same(original));
    });

    test('shared store rejects competing managers and retains uncertain claim', () async {
      final store = InMemoryAuthSessionStore();
      final original = _expiredSession();
      await store.write(original);
      final firstService = _PendingRefreshService();
      final first = AuthSessionManager(store: store, refreshTokenService: firstService);
      final result = first.readValidSession();
      final assertion = expectLater(result, throwsA(isA<RefreshUnconfirmed>()));
      await Future<void>.delayed(Duration.zero);
      expect(firstService.calls, 1);
      final competingService = _PendingRefreshService();
      final second = AuthSessionManager(store: store, refreshTokenService: competingService);
      await expectLater(second.readValidSession(), throwsA(isA<RefreshUnconfirmed>().having((error) => error.session, 'session', same(original))));
      expect(competingService.calls, 0);
      firstService.pending.completeError(const RefreshUnconfirmed());
      await assertion;
      await expectLater(second.readValidSession(), throwsA(isA<RefreshUnconfirmed>().having((error) => error.session, 'session', same(original))));
      expect(competingService.calls, 0);
      expect(await store.read(), same(original));
    });

    test('HTTP rejection forces refresh of a still-current access token', () async {
      final store = InMemoryAuthSessionStore();
      final current = AuthSession(accessToken: 'old', refreshToken: 'refresh', expiresAt: DateTime.now().add(const Duration(hours: 1)));
      const recovered = AuthSession(accessToken: 'new', refreshToken: 'successor');
      await store.write(current);
      final service = _StubRefreshService(recovered);
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      expect(await manager.readValidSession(), same(current));
      expect(await manager.recoverRejectedSession(current), same(recovered));
      expect(await store.read(), same(recovered));
      expect(service.calls, 1);
    });

    test('overlapping 401 recoveries share one forced refresh', () async {
      final store = InMemoryAuthSessionStore();
      final current = AuthSession(accessToken: 'old', refreshToken: 'refresh', expiresAt: DateTime.now().add(const Duration(hours: 1)));
      await store.write(current);
      final service = _PendingRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final first = manager.recoverRejectedSession(current);
      final second = manager.recoverRejectedSession(current);
      await Future<void>.delayed(Duration.zero);
      expect(service.calls, 1);
      const replacement = AuthSession(accessToken: 'new', refreshToken: 'successor');
      service.pending.complete(replacement);
      expect(await first, same(replacement));
      expect(await second, same(replacement));
    });

    test('ordinary reads see a replacement login while an older refresh is pending', () async {
      final store = InMemoryAuthSessionStore();
      final old = _expiredSession();
      const replacement = AuthSession(accessToken: 'login', refreshToken: 'login-refresh');
      await store.write(old);
      final service = _QueuedRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final oldResult = manager.readValidSession();
      final oldAssertion = expectLater(oldResult, throwsA(isA<AuthSessionSuperseded>()));
      await Future<void>.delayed(Duration.zero);
      await store.write(replacement);
      expect(await manager.readValidSession(), same(replacement));
      expect(service.sessions, [old]);
      service.pending.single.complete(const AuthSession(accessToken: 'late', refreshToken: 'late-refresh'));
      await oldAssertion;
      expect(await store.read(), same(replacement));
    });

    test('a replacement login can refresh independently while an older operation is pending', () async {
      final store = InMemoryAuthSessionStore();
      final old = _expiredSession();
      final replacement = AuthSession(accessToken: 'login', refreshToken: 'login-refresh',
        expiresAt: DateTime.now().subtract(const Duration(minutes: 1)));
      const recovered = AuthSession(accessToken: 'recovered', refreshToken: 'successor');
      await store.write(old);
      final service = _QueuedRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final oldResult = manager.readValidSession();
      final oldAssertion = expectLater(oldResult, throwsA(isA<AuthSessionSuperseded>()));
      await Future<void>.delayed(Duration.zero);
      await store.write(replacement);
      final newResult = manager.readValidSession();
      await Future<void>.delayed(Duration.zero);
      expect(service.sessions, [old, replacement]);
      service.pending[1].complete(recovered);
      expect(await newResult, same(recovered));
      service.pending[0].complete(null);
      await oldAssertion;
      expect(await store.read(), same(recovered));
    });

    test('a queued ordinary read reobserves a replacement published during refresh', () async {
      final store = InMemoryAuthSessionStore();
      final old = _expiredSession();
      const replacement = AuthSession(accessToken: 'login', refreshToken: 'login-refresh');
      await store.write(old);
      final service = _QueuedRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final first = manager.readValidSession();
      final firstAssertion = expectLater(first, throwsA(isA<AuthSessionSuperseded>()));
      await Future<void>.delayed(Duration.zero);
      final queued = manager.readValidSession();
      await store.write(replacement);
      service.pending.single.completeError(const RefreshUnconfirmed());
      await firstAssertion;
      expect(await queued, same(replacement));
      expect(service.sessions, [old]);
      expect(await store.read(), same(replacement));
    });

    test('a queued read does not return same credentials when a new revision is already claimed', () async {
      final store = _SnapshotGateStore();
      const current = AuthSession(accessToken: 'current', refreshToken: 'refresh');
      await store.write(current);
      final service = _QueuedRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final first = manager.readValidSession();
      await store.observed.future;
      final queued = manager.readValidSession();
      final assertion = expectLater(queued, throwsA(isA<RefreshUnconfirmed>()));
      await store.write(current);
      final revision = (await store.readSnapshot()).revision;
      expect(await store.claimRefresh(revision), RefreshClaim.acquired);
      store.release.complete();
      expect(await first, same(current));
      await assertion;
      expect(service.sessions, isEmpty);
    });

    test('a 401 for a replacement cannot inherit an older pending refresh', () async {
      for (final outcome in ['success', 'rejection', 'unconfirmed']) {
        final store = InMemoryAuthSessionStore();
        final old = AuthSession(accessToken: 'old', refreshToken: 'old-refresh', expiresAt: DateTime.now().add(const Duration(hours: 1)));
        final replacement = AuthSession(accessToken: 'login', refreshToken: 'login-refresh', expiresAt: DateTime.now().add(const Duration(hours: 1)));
        const recovered = AuthSession(accessToken: 'recovered', refreshToken: 'successor');
        await store.write(old);
        final service = _QueuedRefreshService();
        final manager = AuthSessionManager(store: store, refreshTokenService: service);
        final oldResult = manager.recoverRejectedSession(old);
        final oldAssertion = expectLater(oldResult, throwsA(isA<AuthSessionSuperseded>()));
        await Future<void>.delayed(Duration.zero);
        await store.write(replacement);
        final newResult = manager.recoverRejectedSession(replacement);
        final newAssertion = expectLater(newResult, completion(same(recovered)));
        await Future<void>.delayed(Duration.zero);
        expect(service.sessions, [old, replacement], reason: outcome);
        switch (outcome) {
          case 'success': service.pending[0].complete(const AuthSession(accessToken: 'late', refreshToken: 'late-refresh'));
          case 'rejection': service.pending[0].complete(null);
          case 'unconfirmed': service.pending[0].completeError(const RefreshUnconfirmed());
        }
        await oldAssertion;
        await Future<void>.delayed(Duration.zero);
        expect(service.sessions, [old, replacement], reason: outcome);
        service.pending[1].complete(recovered);
        await newAssertion;
        expect(await store.read(), same(recovered));
      }
    });

    test('a 401 rechecks the store after an older ordinary read returned stale data', () async {
      final store = _SnapshotGateStore();
      final old = AuthSession(accessToken: 'old', refreshToken: 'old-refresh', expiresAt: DateTime.now().add(const Duration(hours: 1)));
      final replacement = AuthSession(accessToken: 'login', refreshToken: 'login-refresh', expiresAt: DateTime.now().add(const Duration(hours: 1)));
      const recovered = AuthSession(accessToken: 'recovered', refreshToken: 'successor');
      await store.write(old);
      final service = _QueuedRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final ordinary = manager.readValidSession();
      await store.observed.future;
      await store.write(replacement);
      final recovery = manager.recoverRejectedSession(replacement);
      store.release.complete();
      expect(await ordinary, same(old));
      await Future<void>.delayed(Duration.zero);
      expect(service.sessions, [replacement]);
      service.pending.single.complete(recovered);
      expect(await recovery, same(recovered));
      expect(await store.read(), same(recovered));
    });

    test('a replacement published after an older confirmed clear can recover its own 401', () async {
      final store = _SettlementGateStore();
      final old = _expiredSession();
      final replacement = AuthSession(accessToken: 'login', refreshToken: 'login-refresh', expiresAt: DateTime.now().add(const Duration(hours: 1)));
      const recovered = AuthSession(accessToken: 'recovered', refreshToken: 'successor');
      await store.write(old);
      final service = _QueuedRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final oldResult = manager.readValidSession();
      await Future<void>.delayed(Duration.zero);
      final recovery = manager.recoverRejectedSession(replacement);
      service.pending[0].complete(null);
      await store.settled.future;
      expect(await store.read(), isNull);
      await store.write(replacement);
      store.release.complete();
      expect(await oldResult, isNull);
      await Future<void>.delayed(Duration.zero);
      expect(service.sessions, [old, replacement]);
      service.pending[1].complete(recovered);
      expect(await recovery, same(recovered));
      expect(await store.read(), same(recovered));
    });

    test('same-credential explicit replacement allows a queued 401 after supersession', () async {
      final store = InMemoryAuthSessionStore();
      final current = _expiredSession();
      const recovered = AuthSession(accessToken: 'recovered', refreshToken: 'successor');
      await store.write(current);
      final service = _QueuedRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final first = manager.recoverRejectedSession(current);
      final assertion = expectLater(first, throwsA(isA<AuthSessionSuperseded>()));
      await Future<void>.delayed(Duration.zero);
      final queued = manager.recoverRejectedSession(current);
      await store.clear();
      await store.write(current);
      service.pending[0].completeError(const RefreshUnconfirmed());
      await assertion;
      await Future<void>.delayed(Duration.zero);
      expect(service.sessions, [current, current]);
      service.pending[1].complete(recovered);
      expect(await queued, same(recovered));
      expect(await store.read(), same(recovered));
    });

    test('a late forced rejection cannot clear a replacement login', () async {
      final store = InMemoryAuthSessionStore();
      final current = AuthSession(accessToken: 'old', refreshToken: 'refresh', expiresAt: DateTime.now().add(const Duration(hours: 1)));
      await store.write(current);
      final service = _PendingRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final result = manager.recoverRejectedSession(current);
      final assertion = expectLater(result, throwsA(isA<AuthSessionSuperseded>()));
      await Future<void>.delayed(Duration.zero);
      const replacement = AuthSession(accessToken: 'login', refreshToken: 'login-refresh');
      await store.write(replacement);
      service.pending.complete(null);
      await assertion;
      expect(await store.read(), same(replacement));
    });

    test('recovery returns a replacement without refreshing the rejected target', () async {
      final store = InMemoryAuthSessionStore();
      const old = AuthSession(accessToken: 'old', refreshToken: 'old-refresh');
      const replacement = AuthSession(accessToken: 'new', refreshToken: 'new-refresh');
      await store.write(replacement);
      final service = _StubRefreshService(const AuthSession(accessToken: 'unused'));
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      expect(await manager.recoverRejectedSession(old), same(replacement));
      expect(service.calls, 0);
      expect(await store.read(), same(replacement));
    });

    test('forced unconfirmed refresh pins recovery even while the token appears valid', () async {
      final store = InMemoryAuthSessionStore();
      final current = AuthSession(accessToken: 'old', refreshToken: 'refresh', expiresAt: DateTime.now().add(const Duration(hours: 1)));
      await store.write(current);
      final service = _PendingRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final result = manager.recoverRejectedSession(current);
      final assertion = expectLater(result, throwsA(isA<RefreshUnconfirmed>()));
      await Future<void>.delayed(Duration.zero);
      service.pending.completeError(const RefreshUnconfirmed());
      await assertion;
      expect((await store.readSnapshot()).refreshClaimed, isTrue);
      await expectLater(manager.readValidSession(), throwsA(isA<RefreshUnconfirmed>().having((error) => error.session, 'session', same(current))));
      final recreated = AuthSessionManager(store: store, refreshTokenService: _StubRefreshService(null));
      await expectLater(recreated.readValidSession(), throwsA(isA<RefreshUnconfirmed>()));
      expect(await store.read(), same(current));
    });

    test('confirmed rejection clears the session and an invalid successor never publishes', () async {
      final store = InMemoryAuthSessionStore();
      const current = AuthSession(accessToken: 'old', refreshToken: 'refresh');
      await store.write(current);
      final rejected = AuthSessionManager(store: store, refreshTokenService: _StubRefreshService(null));
      expect(await rejected.recoverRejectedSession(current), isNull);
      expect(await store.read(), isNull);
      await store.write(current);
      final invalid = AuthSessionManager(store: store, refreshTokenService: _StubRefreshService(current));
      await expectLater(invalid.recoverRejectedSession(current), throwsA(isA<RefreshUnconfirmed>()));
      expect(await store.read(), same(current));
      await store.write(current);
      final unchangedBearer = AuthSessionManager(store: store, refreshTokenService: _StubRefreshService(
        const AuthSession(accessToken: 'old', refreshToken: 'successor')));
      await expectLater(unchangedBearer.recoverRejectedSession(current), throwsA(isA<RefreshUnconfirmed>()));
      expect(await store.read(), same(current));
    });

    test('a generic service cannot replace tenant, subject or session', () async {
      for (final token in [
        directToken(tenantId: otherTenantId, nonce: 'next'),
        directToken(userId: otherUserId, nonce: 'next'),
        directToken(sessionId: otherSessionId, nonce: 'next'),
        'opaque',
      ]) {
        final store = InMemoryAuthSessionStore();
        final current = AuthSession(accessToken: directToken(), refreshToken: 'refresh');
        await store.write(current);
        final service = _StubRefreshService(AuthSession(accessToken: token, refreshToken: 'successor'));
        final manager = AuthSessionManager(store: store, refreshTokenService: service);
        await expectLater(manager.recoverRejectedSession(current), throwsA(isA<RefreshUnconfirmed>()
          .having((error) => error.session, 'session', same(current))));
        expect(service.calls, 1);
        expect(await store.read(), same(current));
      }
    });

    test('same projected lineage can publish a new access nonce', () async {
      final store = InMemoryAuthSessionStore();
      final current = AuthSession(accessToken: directToken(), refreshToken: 'refresh');
      final recovered = AuthSession(accessToken: directToken(nonce: 'next'), refreshToken: 'successor');
      await store.write(current);
      final manager = AuthSessionManager(store: store, refreshTokenService: _StubRefreshService(recovered));
      expect(await manager.recoverRejectedSession(current), same(recovered));
      expect(await store.read(), same(recovered));
    });

    test('a malformed JWT-shaped current token fails before service I/O', () async {
      final store = InMemoryAuthSessionStore();
      const current = AuthSession(accessToken: 'header.payload.signature', refreshToken: 'refresh');
      await store.write(current);
      final service = _StubRefreshService(null);
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      await expectLater(manager.recoverRejectedSession(current), throwsA(isA<RefreshUnconfirmed>()));
      expect(service.calls, 0);
      expect(await store.read(), same(current));
    });

    test('a missing refresh credential still confirms absence for a malformed access projection', () async {
      final store = InMemoryAuthSessionStore();
      const current = AuthSession(accessToken: 'header.payload.signature');
      await store.write(current);
      final service = _StubRefreshService(null);
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      expect(await manager.recoverRejectedSession(current), isNull);
      expect(service.calls, 1);
      expect(await store.read(), isNull);
    });

    test('a late mismatched response cannot mask a replacement login', () async {
      final store = InMemoryAuthSessionStore();
      final current = AuthSession(accessToken: directToken(), refreshToken: 'refresh');
      final replacement = AuthSession(accessToken: directToken(sessionId: otherSessionId), refreshToken: 'replacement');
      await store.write(current);
      final service = _PendingRefreshService();
      final manager = AuthSessionManager(store: store, refreshTokenService: service);
      final result = manager.recoverRejectedSession(current);
      final assertion = expectLater(result, throwsA(isA<AuthSessionSuperseded>()));
      await Future<void>.delayed(Duration.zero);
      await store.write(replacement);
      service.pending.complete(AuthSession(accessToken: directToken(userId: otherUserId, nonce: 'next'), refreshToken: 'successor'));
      await assertion;
      expect(await store.read(), same(replacement));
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
  int calls = 0;

  @override
  Future<AuthSession?> refresh(AuthSession session) async { calls++; return _nextSession; }
}

class _QueuedRefreshService implements RefreshTokenService {
  final sessions = <AuthSession>[];
  final pending = <Completer<AuthSession?>>[];

  @override
  Future<AuthSession?> refresh(AuthSession session) {
    sessions.add(session);
    final result = Completer<AuthSession?>();
    pending.add(result);
    return result.future;
  }
}

class _SnapshotGateStore extends InMemoryAuthSessionStore {
  final observed = Completer<void>();
  final release = Completer<void>();
  bool hold = true;

  @override
  Future<AuthSessionSnapshot> readSnapshot() async {
    final snapshot = await super.readSnapshot();
    if (hold) {
      hold = false;
      observed.complete();
      await release.future;
    }
    return snapshot;
  }
}

class _SettlementGateStore extends InMemoryAuthSessionStore {
  final settled = Completer<void>();
  final release = Completer<void>();
  bool hold = true;

  @override
  Future<bool> settleRefresh(int revision, AuthSession? replacement) async {
    final result = await super.settleRefresh(revision, replacement);
    if (hold) {
      hold = false;
      settled.complete();
      await release.future;
    }
    return result;
  }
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

AuthSession _expiredSession() => AuthSession(
  accessToken: 'old',
  refreshToken: 'old-refresh',
  expiresAt: DateTime.now().subtract(const Duration(minutes: 1)),
);
