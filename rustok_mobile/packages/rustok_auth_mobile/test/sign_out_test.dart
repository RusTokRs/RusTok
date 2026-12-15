import 'dart:async';

import 'package:app_graphql/app_graphql.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:graphql/client.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';

void main() {
  const session = AuthSession(accessToken: 'old', refreshToken: 'old-refresh');
  const replacement = AuthSession(accessToken: 'new', refreshToken: 'new-refresh');

  test('remote failure retains the local session and retries the remote operation', () async {
    final store = InMemoryAuthSessionStore();
    await store.write(session);
    final repository = _Repository()..error = StateError('network');
    final coordinator = SignOutCoordinator();
    await expectLater(coordinator.signOut(repository: repository, store: store, session: session), throwsStateError);
    expect(await store.read(), same(session));
    repository.error = null;
    expect(await coordinator.signOut(repository: repository, store: store, session: session), SignOutResult.completed);
    expect(repository.calls, 2);
    expect(repository.bearers, ['old', 'old']);
    expect(await store.read(), isNull);
  });

  test('confirmed logout retries only local cleanup after a storage failure', () async {
    final store = _FailingStore();
    await store.write(session);
    final repository = _Repository();
    final coordinator = SignOutCoordinator();
    await expectLater(coordinator.signOut(repository: repository, store: store, session: session),
      throwsA(isA<SignOutLocalFailure>()));
    expect(repository.calls, 1);
    expect(await store.read(), same(session));
    store.failClear = false;
    expect(await coordinator.signOut(repository: repository, store: store, session: session), SignOutResult.completed);
    expect(repository.calls, 1);
    expect(repository.bearers, ['old']);
    expect(store.clears, 2);
    expect(await store.read(), isNull);
  });

  test('explicit unauthenticated logout is idempotent and still clears locally', () async {
    final store = InMemoryAuthSessionStore();
    await store.write(session);
    final repository = _Repository()..error = OperationException(graphqlErrors: [
      GraphQLError(message: 'already signed out', extensions: {'code': 'UNAUTHENTICATED'}),
    ]);
    expect(await SignOutCoordinator().signOut(repository: repository, store: store, session: session), SignOutResult.completed);
    expect(await store.read(), isNull);
  });

  test('a locally discovered target is explicitly passed to logout', () async {
    final store = InMemoryAuthSessionStore();
    await store.write(session);
    final repository = _Repository();
    expect(await SignOutCoordinator().signOut(repository: repository, store: store), SignOutResult.completed);
    expect(repository.bearers, ['old']);
    expect(await store.read(), isNull);
  });

  test('each queued session is logged out with its own bearer', () async {
    final store = InMemoryAuthSessionStore();
    await store.write(session);
    final gate = Completer<void>();
    final repository = _Repository();
    repository.onSignOut = () async { if (repository.calls == 1) await gate.future; };
    final coordinator = SignOutCoordinator();
    final first = coordinator.signOut(repository: repository, store: store, session: session);
    final second = coordinator.signOut(repository: repository, store: store, session: replacement);
    await Future<void>.delayed(Duration.zero);
    await store.write(replacement);
    gate.complete();
    expect(await first, SignOutResult.superseded);
    expect(await second, SignOutResult.completed);
    expect(repository.bearers, ['old', 'new']);
    expect(await store.read(), isNull);
  });

  test('a stale target never sends logout with a replacement already in storage', () async {
    final store = InMemoryAuthSessionStore();
    await store.write(replacement);
    final repository = _Repository();
    final result = await SignOutCoordinator().signOut(repository: repository, store: store, session: session);
    expect(result, SignOutResult.superseded);
    expect(repository.calls, 0);
    expect(await store.read(), same(replacement));
  });

  test('a replacement published after remote failure is never logged out by retry', () async {
    final store = InMemoryAuthSessionStore();
    await store.write(session);
    final repository = _Repository()..error = StateError('network');
    final coordinator = SignOutCoordinator();
    await expectLater(coordinator.signOut(repository: repository, store: store, session: session), throwsStateError);
    await store.write(replacement);
    repository.error = null;
    expect(await coordinator.signOut(repository: repository, store: store, session: session), SignOutResult.superseded);
    expect(repository.calls, 1);
    expect(await store.read(), same(replacement));
  });

  test('a replacement published after confirmed logout survives a local retry', () async {
    final store = _FailingStore();
    await store.write(session);
    final repository = _Repository();
    final coordinator = SignOutCoordinator();
    await expectLater(coordinator.signOut(repository: repository, store: store, session: session),
      throwsA(isA<SignOutLocalFailure>()));
    await store.write(replacement);
    expect(await coordinator.signOut(repository: repository, store: store, session: session), SignOutResult.superseded);
    expect(repository.calls, 1);
    expect(store.clears, 1);
    expect(await store.read(), same(replacement));
  });

  test('a replacement published during logout is preserved', () async {
    final store = InMemoryAuthSessionStore();
    await store.write(session);
    final repository = _Repository()..onSignOut = () async { await store.write(replacement); };
    final result = await SignOutCoordinator().signOut(repository: repository, store: store, session: session);
    expect(result, SignOutResult.superseded);
    expect(await store.read(), same(replacement));
  });

  test('overlapping requests for the same session are single-flight', () async {
    final store = InMemoryAuthSessionStore();
    await store.write(session);
    final gate = Completer<void>();
    final repository = _Repository()..onSignOut = () => gate.future;
    final coordinator = SignOutCoordinator();
    final first = coordinator.signOut(repository: repository, store: store, session: session);
    final second = coordinator.signOut(repository: repository, store: store, session: session);
    expect(identical(first, second), isTrue);
    await Future<void>.delayed(Duration.zero);
    expect(repository.calls, 1);
    gate.complete();
    expect(await first, SignOutResult.completed);
    expect(await second, SignOutResult.completed);
  });

  test('a different session waits for the old operation and starts its own logout', () async {
    final store = InMemoryAuthSessionStore();
    await store.write(session);
    final gate = Completer<void>();
    final repository = _Repository();
    repository.onSignOut = () async { if (repository.calls == 1) await gate.future; };
    final coordinator = SignOutCoordinator();
    final first = coordinator.signOut(repository: repository, store: store, session: session);
    final second = coordinator.signOut(repository: repository, store: store, session: replacement);
    await Future<void>.delayed(Duration.zero);
    expect(repository.calls, 1);
    await store.write(replacement);
    gate.complete();
    expect(await first, SignOutResult.superseded);
    expect(await second, SignOutResult.completed);
    expect(repository.calls, 2);
    expect(await store.read(), isNull);
  });

  test('recovery preserves an already-published replacement when a target is known', () async {
    final store = InMemoryAuthSessionStore();
    await store.write(replacement);
    expect(await discardStoredAuthSession(store, expected: session), isFalse);
    expect(await store.read(), same(replacement));
  });

  test('recovery preserves a replacement published during the current-session read', () async {
    final store = _ReplacingStore();
    await store.write(session);
    expect(await discardStoredAuthSession(store), isFalse);
    expect(await store.read(), same(replacement));
  });

  test('explicit recovery clears only the session observed at the time', () async {
    final store = InMemoryAuthSessionStore();
    await store.write(session);
    expect(await discardStoredAuthSession(store), isTrue);
    expect(await store.read(), isNull);
    expect(await discardStoredAuthSession(store), isFalse);
  });
}

class _Repository implements AuthRepository {
  int calls = 0;
  final bearers = <String?>[];
  Object? error;
  Future<void> Function()? onSignOut;
  @override
  Future<AuthSession> signIn(String email, String password) async => throw UnsupportedError('not used');
  @override
  Future<String?> currentEmail({String? accessToken}) async => null;
  @override
  Future<void> signOut({String? accessToken}) async {
    calls++;
    bearers.add(accessToken);
    if (error != null) throw error!;
    if (onSignOut != null) await onSignOut!();
  }
}

class _FailingStore extends InMemoryAuthSessionStore {
  bool failClear = true;
  int clears = 0;
  @override
  Future<bool> clearIfCurrentSession(AuthSession session) async {
    clears++;
    if (failClear) throw StateError('storage unavailable');
    return await super.clearIfCurrentSession(session);
  }
}

class _ReplacingStore extends InMemoryAuthSessionStore {
  @override
  Future<AuthSession?> read() async {
    final current = await super.read();
    if (current?.accessToken == 'old') {
      await write(const AuthSession(accessToken: 'new', refreshToken: 'new-refresh'));
    }
    return current;
  }
}
