import 'dart:convert';

import 'package:app_graphql/app_graphql.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';

abstract interface class SecureSessionStorage {
  Future<String?> read(String key);
  Future<void> write(String key, String value);
  Future<void> delete(String key);
}

class FlutterSecureSessionStorage implements SecureSessionStorage {
  FlutterSecureSessionStorage() : _storage = const FlutterSecureStorage();
  final FlutterSecureStorage _storage;

  @override
  Future<String?> read(String key) => _storage.read(key: key);
  @override
  Future<void> write(String key, String value) => _storage.write(key: key, value: value);
  @override
  Future<void> delete(String key) => _storage.delete(key: key);
}

AuthSessionStore createSecureAuthSessionStore(String key) =>
    SecureAuthSessionStore(storage: FlutterSecureSessionStorage(), key: key);

/// One durable entry owns the revision and refresh claim together. All writes
/// in this store are serialized so claim/settlement cannot race with login.
class SecureAuthSessionStore implements AuthSessionStore {
  SecureAuthSessionStore({required this.storage, required this.key});
  final SecureSessionStorage storage;
  final String key;
  Future<void> _tail = Future<void>.value();

  Future<T> _serial<T>(Future<T> Function() operation) {
    final result = _tail.then((_) => operation());
    _tail = result.then<void>((_) {}, onError: (Object _, StackTrace __) {});
    return result;
  }

  Future<_StoredState> _read() async {
    final String? value;
    try {
      value = await storage.read(key);
    } catch (_) {
      throw StateError('Secure session storage is unavailable');
    }
    if (value == null) return const _StoredState();
    final Object? data;
    try { data = jsonDecode(value); } catch (_) { throw const FormatException('Secure session data is invalid'); }
    if (data is! Map<String, dynamic>) throw const FormatException('Secure session data is invalid');
    final revision = data['revision'];
    final claimed = data['claimed'];
    if (revision is! int || revision < 0 || claimed is! bool) throw const FormatException('Secure session data is invalid');
    final raw = data['session'];
    if (raw == null) return _StoredState(revision: revision, claimed: false);
    if (raw is! Map<String, dynamic>) throw const FormatException('Secure session data is invalid');
    final access = raw['accessToken'];
    final refresh = raw['refreshToken'];
    final expires = raw['expiresAt'];
    if (access is! String || access.isEmpty || (refresh != null && (refresh is! String || refresh.isEmpty)) ||
        (expires != null && (expires is! String || DateTime.tryParse(expires) == null))) {
      throw const FormatException('Secure session data is invalid');
    }
    return _StoredState(revision: revision, claimed: claimed, session: AuthSession(accessToken: access,
      refreshToken: refresh as String?, expiresAt: expires == null ? null : DateTime.parse(expires as String)));
  }

  Future<void> _persist(_StoredState state) async {
    final data = <String, dynamic>{'revision': state.revision, 'claimed': state.claimed,
      'session': state.session == null ? null : <String, dynamic>{
        'accessToken': state.session!.accessToken, 'refreshToken': state.session!.refreshToken,
        'expiresAt': state.session!.expiresAt?.toUtc().toIso8601String(),
      }};
    try { await storage.write(key, jsonEncode(data)); }
    catch (_) { throw StateError('Secure session storage is unavailable'); }
  }

  @override
  Future<AuthSession?> read() => _serial(() async => (await _read()).session);

  @override
  Future<AuthSessionSnapshot> readSnapshot() => _serial(() async {
    final state = await _read();
    return AuthSessionSnapshot(revision: state.revision, session: state.session, refreshClaimed: state.claimed);
  });

  @override
  Future<void> write(AuthSession session) => _serial(() async {
    if (session.accessToken.trim().isEmpty) throw const FormatException('An access token is required');
    final state = await _read();
    await _persist(_StoredState(revision: state.revision + 1, session: session));
  });

  @override
  Future<void> clear() => _serial(() async {
    final state = await _read();
    await _persist(_StoredState(revision: state.revision + 1));
  });

  @override
  Future<bool> clearIfCurrentSession(AuthSession session) => _serial(() async {
    final state = await _read();
    if (state.session == null || !state.session!.hasSameCredentials(session)) return false;
    await _persist(_StoredState(revision: state.revision + 1));
    return true;
  });

  @override
  Future<RefreshClaim> claimRefresh(int revision) => _serial(() async {
    final state = await _read();
    if (state.revision != revision || state.session == null) return RefreshClaim.superseded;
    if (state.claimed) return RefreshClaim.alreadyAttempted;
    await _persist(_StoredState(revision: revision, claimed: true, session: state.session));
    return RefreshClaim.acquired;
  });

  @override
  Future<bool> settleRefresh(int revision, AuthSession? replacement) => _serial(() async {
    final state = await _read();
    if (state.revision != revision || !state.claimed) return false;
    await _persist(_StoredState(revision: revision + 1, session: replacement));
    return true;
  });
}

class _StoredState {
  const _StoredState({this.revision = 0, this.claimed = false, this.session});
  final int revision;
  final bool claimed;
  final AuthSession? session;
}
