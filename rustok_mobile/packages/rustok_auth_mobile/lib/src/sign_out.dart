import 'package:app_graphql/app_graphql.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'repository.dart';

enum SignOutResult { completed, superseded }

class SignOutLocalFailure implements Exception {
  const SignOutLocalFailure();

  @override
  String toString() => 'Confirmed sign-out could not be saved on this device';
}

/// A host-owned provider keeps confirmed remote logout across local retries.
final signOutCoordinatorProvider = Provider<SignOutCoordinator>((_) => SignOutCoordinator());

class SignOutCoordinator {
  AuthSession? _target;
  bool _remoteConfirmed = false;
  Future<SignOutResult>? _inFlight;

  Future<SignOutResult> signOut({
    required AuthRepository repository,
    required AuthSessionStore store,
    AuthSession? session,
  }) {
    final active = _inFlight;
    if (active != null) {
      if (session == null || (_target != null && _target!.hasSameCredentials(session))) return active;
      return active.then<SignOutResult>(
        (_) => signOut(repository: repository, store: store, session: session),
        onError: (Object _, StackTrace __) => signOut(repository: repository, store: store, session: session),
      );
    }
    if (session != null && _target != null && !_target!.hasSameCredentials(session)) _reset();
    if (session != null) _target = session;
    late final Future<SignOutResult> operation;
    operation = _run(repository, store, session).whenComplete(() {
      if (identical(_inFlight, operation)) _inFlight = null;
    });
    _inFlight = operation;
    return operation;
  }

  Future<SignOutResult> _run(AuthRepository repository, AuthSessionStore store, AuthSession? session) async {
    final target = session ?? await store.read();
    if (_target != null && (target == null || !_target!.hasSameCredentials(target))) _reset();
    _target = target;
    if (target != null) {
      final AuthSession? current;
      try { current = await store.read(); }
      catch (_) {
        if (_remoteConfirmed) throw const SignOutLocalFailure();
        rethrow;
      }
      if (current != null && !current.hasSameCredentials(target)) {
        _reset();
        return SignOutResult.superseded;
      }
    }
    if (!_remoteConfirmed) {
      try {
        await repository.signOut(accessToken: target?.accessToken);
      } catch (error) {
        if (authFailure(error)?.kind != AuthFailureKind.unauthenticated) rethrow;
      }
      _remoteConfirmed = true;
    }
    if (target == null) {
      _reset();
      return SignOutResult.completed;
    }
    try {
      if (!await store.clearIfCurrentSession(target)) {
        final current = await store.read();
        if (current != null && !current.hasSameCredentials(target)) {
          _reset();
          return SignOutResult.superseded;
        }
      }
    } catch (_) {
      throw const SignOutLocalFailure();
    }
    _reset();
    return SignOutResult.completed;
  }

  void _reset() {
    _target = null;
    _remoteConfirmed = false;
  }
}

/// Explicit recovery action. A replacement published during the read is never
/// cleared; callers should invalidate their session providers afterwards.
Future<bool> discardStoredAuthSession(AuthSessionStore store, {AuthSession? expected}) async {
  if (expected != null) return store.clearIfCurrentSession(expected);
  final current = await store.read();
  if (current == null) return false;
  return store.clearIfCurrentSession(current);
}
