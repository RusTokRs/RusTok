import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:app_storage/app_storage.dart';

/// Tenant-scoped cart reference owned by the Catalog module.
///
/// The host selects the flooding-free durable backing (secure storage by
/// default, an explicit host-owned JSON file when configured); the module owns
/// the record shape, the tombstone and the hydration contract.

const storefrontCartStorageKeyPrefix = 'rustok.storefront.cart_id';

/// Tenant-scoped durable key for the cart reference. The host may select a
/// different prefix through its runtime configuration.
String storefrontCartStorageKey(String tenantSlug, {String prefix = storefrontCartStorageKeyPrefix}) =>
    '$prefix:${Uri.encodeComponent(tenantSlug)}';

abstract interface class StorefrontCartIdStore {
  /// Synchronous cache; await readiness before interpreting a missing value.
  String? read();
  FutureOr<void> write(String? cartId);
  FutureOr<void> clear();
}

abstract interface class StorefrontCartIdStoreHydration {
  Future<void> ready();
}

abstract interface class StorefrontCartIdStoreConditionalClear {
  Future<void> clearIfMatches(String cartId);
}

extension StorefrontCartIdStoreReadiness on StorefrontCartIdStore {
  Future<void> ready() {
    final store = this;
    return store is StorefrontCartIdStoreHydration ? (store as StorefrontCartIdStoreHydration).ready() : Future<void>.value();
  }

  Future<void> clearIfMatches(String cartId) async {
    final store = this;
    if (store is StorefrontCartIdStoreConditionalClear) {
      await (store as StorefrontCartIdStoreConditionalClear).clearIfMatches(cartId);
      return;
    }
    await ready();
    if (read()?.toLowerCase() == cartId.toLowerCase()) await clear();
  }
}

abstract interface class StorefrontCartIdPersistence {
  String? readCartId(String key);
  void writeCartId(String key, String cartId);
  void removeCartId(String key);
}

class DurableStorefrontCartIdStore implements StorefrontCartIdStore, StorefrontCartIdStoreHydration, StorefrontCartIdStoreConditionalClear {
  DurableStorefrontCartIdStore({
    required StorefrontCartIdPersistence persistence,
    required String key,
  })  : _persistence = persistence,
        _key = key;

  final StorefrontCartIdPersistence _persistence;
  final String _key;

  @override
  Future<void> ready() async { read(); }

  @override
  String? read() => _normalizeCartId(_persistence.readCartId(_key));

  @override
  Future<void> write(String? cartId) async {
    final normalized = _normalizeCartId(cartId);
    if (normalized == null) {
      await clear();
      return;
    }
    _persistence.writeCartId(_key, normalized);
  }

  @override
  Future<void> clear() async {
    _persistence.removeCartId(_key);
  }

  @override
  Future<void> clearIfMatches(String cartId) async {
    if (read()?.toLowerCase() == cartId.toLowerCase()) await clear();
  }
}

/// Secure, tenant-scoped cart reference. Await ready before trusting persisted
/// state; writes are serialized and a tombstone prevents reseeding.
class SecureStorefrontCartIdStore implements StorefrontCartIdStore, StorefrontCartIdStoreHydration, StorefrontCartIdStoreConditionalClear {
  SecureStorefrontCartIdStore({required this.storage, required this.key, String? initialCartId})
    : _initialCartId = _normalizeCartId(initialCartId);

  final SecureValueStore storage;
  final String key;
  final String? _initialCartId;
  Future<void>? _initialization;
  Future<void> _tail = Future<void>.value();
  String? _value;

  Future<T> _serial<T>(Future<T> Function() operation) {
    final result = _tail.then((_) => operation());
    _tail = result.then<void>((_) {}, onError: (Object _, StackTrace __) {});
    return result;
  }

  Future<void> _hydrate() {
    final pending = _initialization;
    if (pending != null) return pending;
    final future = _read();
    _initialization = future;
    future.then<void>((_) {}, onError: (Object _, StackTrace __) {
      if (identical(_initialization, future)) _initialization = null;
    });
    return future;
  }

  Future<void> _read() async {
    final String? raw;
    try { raw = await storage.read(key); }
    catch (_) { throw StateError('Cart storage is unavailable'); }
    if (raw == null) {
      if (_initialCartId != null) await _persist(_initialCartId);
      _value = _initialCartId;
    } else {
      final Object? data;
      try { data = jsonDecode(raw); }
      catch (_) { throw const FormatException('Stored cart reference is invalid'); }
      if (data is! Map<String, dynamic> || !data.containsKey('cartId')) {
        throw const FormatException('Stored cart reference is invalid');
      }
      final id = data['cartId'];
      if (id != null && (id is! String || _normalizeCartId(id) == null)) {
        throw const FormatException('Stored cart reference is invalid');
      }
      _value = id == null ? null : _normalizeCartId(id as String);
    }
  }

  Future<void> _persist(String? id) async {
    try { await storage.write(key, jsonEncode({'cartId': id})); }
    catch (_) { throw StateError('Cart storage is unavailable'); }
  }

  @override
  Future<void> ready() async { await _hydrate(); await _tail; }

  @override
  String? read() => _value;

  @override
  Future<void> write(String? cartId) => _serial(() async {
    await _hydrate();
    final normalized = _normalizeCartId(cartId);
    await _persist(normalized);
    _value = normalized;
  });

  @override
  Future<void> clear() => write(null);

  @override
  Future<void> clearIfMatches(String cartId) => _serial(() async {
    await _hydrate();
    if (_value?.toLowerCase() != cartId.toLowerCase()) return;
    await _persist(null);
    _value = null;
  });
}

class InMemoryStorefrontCartIdPersistence implements StorefrontCartIdPersistence {
  InMemoryStorefrontCartIdPersistence({
    String? initialCartId,
    String initialKey = storefrontCartStorageKeyPrefix,
  }) {
    final normalized = _normalizeCartId(initialCartId);
    if (normalized != null) {
      _values[initialKey] = normalized;
    }
  }

  final Map<String, String> _values = <String, String>{};

  @override
  String? readCartId(String key) => _values[key];

  @override
  void writeCartId(String key, String cartId) {
    _values[key] = cartId;
  }

  @override
  void removeCartId(String key) {
    _values.remove(key);
  }
}

class FileStorefrontCartIdPersistence implements StorefrontCartIdPersistence {
  FileStorefrontCartIdPersistence(
    this.file, {
    String? initialCartId,
  }) : _initialCartId = _normalizeCartId(initialCartId);

  final File file;
  final String? _initialCartId;
  bool _initialSeeded = false;

  @override
  String? readCartId(String key) {
    final values = _readValues();
    if (values.containsKey(key)) return _normalizeCartId(values[key]);
    if (_initialCartId != null && !_initialSeeded) {
      writeCartId(key, _initialCartId);
      return _initialCartId;
    }
    return null;
  }

  @override
  void writeCartId(String key, String cartId) {
    _initialSeeded = true;
    final values = _readValues()..[key] = cartId;
    _writeValues(values);
  }

  @override
  void removeCartId(String key) {
    _initialSeeded = true;
    final values = _readValues()..[key] = '';
    _writeValues(values);
  }

  Map<String, String> _readValues() {
    if (!file.existsSync()) {
      return <String, String>{};
    }

    try {
      final decoded = jsonDecode(file.readAsStringSync());
      if (decoded is Map<String, dynamic>) {
        return decoded.map(
          (key, value) => MapEntry(key, value is String ? value : '$value'),
        );
      }
    } on FormatException {
      return <String, String>{};
    } on FileSystemException {
      return <String, String>{};
    }

    return <String, String>{};
  }

  void _writeValues(Map<String, String> values) {
    file.parent.createSync(recursive: true);
    file.writeAsStringSync(jsonEncode(values));
  }
}

String? _normalizeCartId(String? cartId) {
  final trimmed = cartId?.trim();
  return trimmed == null || trimmed.isEmpty ? null : trimmed;
}
