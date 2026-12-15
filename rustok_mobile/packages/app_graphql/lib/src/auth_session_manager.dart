import 'auth_session_store.dart';
import 'direct_access_projection.dart';
import 'refresh_token_service.dart';

/// The original request no longer owns the current local session.
class AuthSessionSuperseded implements Exception {
  const AuthSessionSuperseded();

  @override
  String toString() => 'Session changed during refresh';
}

class AuthSessionManager {
  AuthSessionManager({
    required AuthSessionStore store,
    required RefreshTokenService refreshTokenService,
  }) : _store = store,
       _refreshTokenService = refreshTokenService;

  final AuthSessionStore _store;
  final RefreshTokenService _refreshTokenService;

  _AuthSessionOperation? _inFlight;

  Future<AuthSession?> readValidSession() {
    final active = _inFlight;
    if (active == null) return _start();
    return _joinRead(active);
  }

  Future<AuthSession?> _start({AuthSession? rejected}) {
    final active = _inFlight;
    if (active != null) return active.future;
    final operation = _AuthSessionOperation(Future.sync(_store.readSnapshot));
    operation.future = _readValidSession(operation.snapshot, rejected: rejected).whenComplete(() {
      if (identical(_inFlight, operation)) _inFlight = null;
    });
    _inFlight = operation;
    return operation.future;
  }

  void _detach(_AuthSessionOperation operation) {
    if (!identical(_inFlight, operation)) return;
    _inFlight = null;
    // The original caller still receives its result. A superseded host read
    // may no longer have a listener when it later reports supersession.
    operation.future.then<void>((_) {}, onError: (Object _, StackTrace __) {});
  }

  Future<AuthSession?> _joinRead(_AuthSessionOperation active) async {
    final current = await _store.readSnapshot();
    final original = await active.snapshot;
    if (current.revision != original.revision) {
      _detach(active);
      if (current.session == null) return null;
      if (!current.session!.isExpired && !current.refreshClaimed) return current.session;
      return readValidSession();
    }

    AuthSession? result;
    Object? failure;
    StackTrace? failureStack;
    try { result = await active.future; } catch (error, stack) { failure = error; failureStack = stack; }
    final latest = await _store.readSnapshot();
    if (latest.revision != original.revision && (failure != null || result == null ||
        latest.session == null || latest.refreshClaimed || !latest.session!.hasSameCredentials(result))) {
      _detach(active);
      if (latest.session == null) return null;
      if (!latest.session!.isExpired && !latest.refreshClaimed) return latest.session;
      return readValidSession();
    }
    if (failure != null) Error.throwWithStackTrace(failure, failureStack!);
    return result;
  }

  /// HTTP 401 proves that the presented access token was rejected, not that
  /// its refresh lineage is dead. Force one revisioned refresh if it is still
  /// current; a replacement login is returned without touching it.
  Future<AuthSession?> recoverRejectedSession(AuthSession rejected) async {
    while (true) {
      final active = _inFlight;
      if (active == null) return _start(rejected: rejected);
      final current = await _store.readSnapshot();
      final original = await active.snapshot;
      if (current.revision != original.revision) {
        _detach(active);
        if (current.session == null || !current.session!.hasSameCredentials(rejected)) return current.session;
        continue;
      }
      if (current.session == null || !current.session!.hasSameCredentials(rejected)) return current.session;

      Object? failure;
      StackTrace? failureStack;
      try { await active.future; } catch (error, stack) { failure = error; failureStack = stack; }
      // The active read/refresh can belong to another login. Re-observe the
      // store rather than returning its stale result or inheriting its failure.
      final latest = await _store.readSnapshot();
      if (latest.revision != original.revision) {
        _detach(active);
        if (latest.session == null || !latest.session!.hasSameCredentials(rejected)) return latest.session;
        continue;
      }
      if (failure != null && failure is! AuthSessionSuperseded &&
          (failure is! RefreshUnconfirmed || latest.refreshClaimed)) {
        Error.throwWithStackTrace(failure, failureStack!);
      }
    }
  }

  Future<AuthSession?> _readValidSession(Future<AuthSessionSnapshot> snapshotFuture, {AuthSession? rejected}) async {
    final snapshot = await snapshotFuture;
    final current = snapshot.session;
    if (current == null) return null;
    if (rejected != null && !current.hasSameCredentials(rejected)) return current;
    if (rejected == null && !current.isExpired && !snapshot.refreshClaimed) return current;
    if (snapshot.refreshClaimed) throw RefreshUnconfirmed(current);

    switch (await _store.claimRefresh(snapshot.revision)) {
      case RefreshClaim.superseded:
        throw const AuthSessionSuperseded();
      case RefreshClaim.alreadyAttempted:
        throw RefreshUnconfirmed(current);
      case RefreshClaim.acquired:
        break;
    }

    final expected = directAccessProjection(current.accessToken);
    // Opaque credential-only callers remain supported; a malformed JWT-shaped
    // projection must not silently downgrade to an unbound refresh.
    if (current.refreshToken?.trim().isNotEmpty == true &&
        expected == null && current.accessToken.contains('.')) {
      throw RefreshUnconfirmed(current);
    }
    final AuthSession? refreshed;
    try {
      refreshed = await _refreshTokenService.refresh(current);
    } catch (error) {
      // Do not release an uncertain claim: a recreated manager must not
      // start a fresh operation with a potentially spent refresh token.
      if ((await _store.readSnapshot()).revision != snapshot.revision) {
        throw const AuthSessionSuperseded();
      }
      if (error is RefreshUnconfirmed && (error.session == null || !error.session!.hasSameCredentials(current))) {
        throw RefreshUnconfirmed(current);
      }
      rethrow;
    }

    if (refreshed != null && (refreshed.accessToken.trim().isEmpty ||
        (refreshed.refreshToken != null && refreshed.refreshToken!.trim().isEmpty) ||
        refreshed.isExpired || refreshed.accessToken == current.accessToken ||
        refreshed.hasSameCredentials(current) ||
        (expected != null && !expected.matches(directAccessProjection(refreshed.accessToken))))) {
      if ((await _store.readSnapshot()).revision != snapshot.revision) {
        throw const AuthSessionSuperseded();
      }
      throw RefreshUnconfirmed(current);
    }
    // Both success and confirmed rejection are conditional writes. A late
    // response must neither restore a logged-out session nor clear a new one.
    if (!await _store.settleRefresh(snapshot.revision, refreshed)) {
      throw const AuthSessionSuperseded();
    }
    return refreshed;
  }
}

class _AuthSessionOperation {
  _AuthSessionOperation(this.snapshot);

  final Future<AuthSessionSnapshot> snapshot;
  late final Future<AuthSession?> future;
}
