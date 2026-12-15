import 'dart:convert';

import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';

/// Stores only a random operation key and request digest, never checkout data.
class SecureStorefrontCheckoutAttemptStore implements CheckoutAttemptStore, CheckoutAttemptRecovery {
  SecureStorefrontCheckoutAttemptStore({required this.storage, required this.namespace});

  final SecureSessionStorage storage;
  final String namespace;
  Future<void> _tail = Future<void>.value();

  String _key(String cartId) => '$namespace:${Uri.encodeComponent(cartId.trim().toLowerCase())}';

  Future<T> _serial<T>(Future<T> Function() operation) {
    final result = _tail.then((_) => operation());
    _tail = result.then<void>((_) {}, onError: (Object _, StackTrace __) {});
    return result;
  }

  Future<_StoredAttempt?> _read(String cartId) async {
    if (cartId.trim().isEmpty) throw const CheckoutAttemptUnavailable();
    final String? raw;
    try { raw = await storage.read(_key(cartId)); }
    catch (_) { throw const CheckoutAttemptUnavailable(); }
    if (raw == null) return null;
    final Object? value;
    try { value = jsonDecode(raw); }
    catch (_) { throw const CheckoutAttemptUnavailable(); }
    if (value is! Map<String, dynamic>) throw const CheckoutAttemptUnavailable();
    final attempt = value['key'];
    final fingerprint = value['fingerprint'];
    if (attempt is! String || !_digest(attempt) || attempt == '0000000000000000000000000000000000000000000000000000000000000000' ||
        fingerprint is! String || !_digest(fingerprint)) throw const CheckoutAttemptUnavailable();
    return _StoredAttempt(attempt, fingerprint);
  }

  @override
  Future<String> keyFor(String cartId, String fingerprint) => _serial(() async {
    if (!_digest(fingerprint)) throw const CheckoutAttemptUnavailable();
    final stored = await _read(cartId);
    if (stored != null) return stored.match(fingerprint);
    final attempt = newCheckoutAttemptKey();
    try { await storage.write(_key(cartId), jsonEncode({'key': attempt, 'fingerprint': fingerprint})); }
    catch (_) { throw const CheckoutAttemptUnavailable(); }
    return attempt;
  });

  @override
  Future<bool> contains(String cartId) => _serial(() async => (await _read(cartId)) != null);

  @override
  Future<String?> existing(String cartId, String fingerprint) => _serial(() async {
    if (!_digest(fingerprint)) throw const CheckoutAttemptUnavailable();
    return (await _read(cartId))?.match(fingerprint);
  });

  @override
  Future<void> clear(String cartId) => _serial(() async {
    if (cartId.trim().isEmpty) throw const CheckoutAttemptUnavailable();
    try { await storage.delete(_key(cartId)); }
    catch (_) { throw const CheckoutAttemptUnavailable(); }
  });
}

final _checkoutDigest = RegExp(r'^[0-9a-f]{64}$');

bool _digest(String value) => _checkoutDigest.hasMatch(value);

class _StoredAttempt {
  const _StoredAttempt(this.key, this.fingerprint);
  final String key;
  final String fingerprint;

  String match(String requested) {
    if (fingerprint != requested) throw const CheckoutAttemptConflict();
    return key;
  }
}
