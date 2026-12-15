class AuthSession {
  const AuthSession({
    required this.accessToken,
    this.refreshToken,
    this.expiresAt,
  });

  final String accessToken;
  final String? refreshToken;
  final DateTime? expiresAt;

  bool get isExpired => isExpiredAt(DateTime.now());

  bool hasSameCredentials(AuthSession other) => accessToken == other.accessToken &&
      refreshToken == other.refreshToken && expiresAt?.microsecondsSinceEpoch == other.expiresAt?.microsecondsSinceEpoch;

  bool isExpiredAt(DateTime now) {
    return expiresAt != null && !now.isBefore(expiresAt!);
  }
}

/// A store-local revision identifies one publication, not just token bytes.
class AuthSessionSnapshot {
  const AuthSessionSnapshot({required this.revision, required this.session, this.refreshClaimed = false});

  final int revision;
  final AuthSession? session;
  /// An uncertain attempt owns this revision until explicit replacement.
  final bool refreshClaimed;
}

enum RefreshClaim { acquired, superseded, alreadyAttempted }

abstract class AuthSessionStore {
  Future<AuthSession?> read();

  /// Atomically read the session and its non-reused store-local revision.
  Future<AuthSessionSnapshot> readSnapshot();

  /// Login or explicit replacement. Always advance the revision.
  Future<void> write(AuthSession session);

  /// Local logout. Always advance the revision, even if already empty.
  Future<void> clear();

  /// Atomically clear only the rejected credentials. A new login/refresh must
  /// survive a late unauthenticated response from the previous credentials.
  Future<bool> clearIfCurrentSession(AuthSession session);

  /// Atomically admit at most one refresh for the supplied revision.
  /// An unconfirmed attempt keeps this claim until explicit replacement.
  Future<RefreshClaim> claimRefresh(int revision);

  /// Atomically replace or clear only the claimed, still-current revision.
  /// A false result must not modify the store. A read followed by a write
  /// is NOT a valid implementation of this contract.
  Future<bool> settleRefresh(int revision, AuthSession? replacement);
}

class InMemoryAuthSessionStore implements AuthSessionStore {
  AuthSession? _session;
  int _revision = 0;
  bool _refreshClaimed = false;

  void _replace(AuthSession? replacement) {
    _session = replacement;
    _revision++;
    _refreshClaimed = false;
  }

  @override
  Future<void> clear() async {
    _replace(null);
  }

  @override
  Future<bool> clearIfCurrentSession(AuthSession session) async {
    if (_session == null || !_session!.hasSameCredentials(session)) return false;
    _replace(null);
    return true;
  }

  @override
  Future<AuthSession?> read() async => _session;

  @override
  Future<AuthSessionSnapshot> readSnapshot() async =>
      AuthSessionSnapshot(revision: _revision, session: _session, refreshClaimed: _refreshClaimed);

  @override
  Future<void> write(AuthSession session) async {
    _replace(session);
  }

  @override
  Future<RefreshClaim> claimRefresh(int revision) async {
    if (revision != _revision || _session == null) {
      return RefreshClaim.superseded;
    }
    if (_refreshClaimed) {
      return RefreshClaim.alreadyAttempted;
    }
    _refreshClaimed = true;
    return RefreshClaim.acquired;
  }

  @override
  Future<bool> settleRefresh(int revision, AuthSession? replacement) async {
    if (revision != _revision || !_refreshClaimed) {
      return false;
    }
    _replace(replacement);
    return true;
  }
}
