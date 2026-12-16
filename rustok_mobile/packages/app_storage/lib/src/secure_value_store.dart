import 'package:flutter_secure_storage/flutter_secure_storage.dart';

/// Small durable secret/reference store owned by the platform foundation.
///
/// A [SecureValueStore] keeps device-scoped values that must survive process
/// restarts and must not appear in plain-text preferences: session
/// credentials, the tenant-scoped cart reference and idempotency proofs.
/// Callers serialize their own record semantics; this seam transports opaque
/// strings only.
abstract interface class SecureValueStore {
  Future<String?> read(String key);

  Future<void> write(String key, String value);

  Future<void> delete(String key);
}

/// Keychain/Keystore-backed implementation selected by the host application.
class FlutterSecureValueStore implements SecureValueStore {
  FlutterSecureValueStore({FlutterSecureStorage storage = const FlutterSecureStorage()})
      : _storage = storage;

  final FlutterSecureStorage _storage;

  @override
  Future<String?> read(String key) => _storage.read(key: key);

  @override
  Future<void> write(String key, String value) => _storage.write(key: key, value: value);

  @override
  Future<void> delete(String key) => _storage.delete(key: key);
}
