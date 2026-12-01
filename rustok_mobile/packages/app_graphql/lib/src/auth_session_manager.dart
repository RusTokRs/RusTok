import 'auth_session_store.dart';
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

  Future<AuthSession?>? _inFlight;

  Future<AuthSession?> readValidSession() {
    return _inFlight ??= _readValidSession().whenComplete(() {
      _inFlight = null;
    });
  }

  Future<AuthSession?> _readValidSession() async {
    final snapshot = await _store.readSnapshot();
    final current = snapshot.session;
    if (current == null || !current.isExpired) {
      return current;
    }

    switch (await _store.claimRefresh(snapshot.revision)) {
      case RefreshClaim.superseded:
        throw const AuthSessionSuperseded();
      case RefreshClaim.alreadyAttempted:
        throw const RefreshUnconfirmed();
      case RefreshClaim.acquired:
        break;
    }

    final AuthSession? refreshed;
    try {
      refreshed = await _refreshTokenService.refresh(current);
    } catch (_) {
      // Do not release an uncertain claim: a recreated manager must not
      // start a fresh operation with a potentially spent refresh token.
      if ((await _store.readSnapshot()).revision != snapshot.revision) {
        throw const AuthSessionSuperseded();
      }
      rethrow;
    }

    // Both success and confirmed rejection are conditional writes. A late
    // response must neither restore a logged-out session nor clear a new one.
    if (!await _store.settleRefresh(snapshot.revision, refreshed)) {
      throw const AuthSessionSuperseded();
    }
    return refreshed;
  }
}
