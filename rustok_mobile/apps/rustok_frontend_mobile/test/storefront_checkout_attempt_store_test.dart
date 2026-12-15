import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';
import 'package:rustok_frontend_mobile/data/storefront_checkout_attempt_store.dart';

void main() {
  const cart = '123e4567-e89b-12d3-a456-426614174000';
  const input = CheckoutInput(cartId: cart, fullName: 'Private Customer', email: 'private@example.com',
    phone: 'private-phone', countryCode: 'US', city: 'Private City', street: 'Private Street', postalCode: '12345',
    notes: 'Private note', selections: []);
  final digest = checkoutInputFingerprint(input, 'en');

  test('retains a single key across instances and serial calls, without raw data', () async {
    final storage = _MemoryStorage();
    final first = SecureStorefrontCheckoutAttemptStore(storage: storage, namespace: 'tenant-a');
    final results = await Future.wait([first.keyFor(cart, digest), first.keyFor(cart.toUpperCase(), digest)]);
    expect(results.first, matches(RegExp(r'^[0-9a-f]{64}$')));
    expect(results.first, isNot('0000000000000000000000000000000000000000000000000000000000000000'));
    expect(results.last, results.first);
    final recreated = SecureStorefrontCheckoutAttemptStore(storage: storage, namespace: 'tenant-a');
    expect(await recreated.keyFor(cart, digest), results.first);
    final raw = storage.values.values.single;
    final stored = jsonDecode(raw) as Map<String, dynamic>;
    expect(stored, {'key': results.first, 'fingerprint': digest});
    for (final private in ['Private', 'private@example.com', 'private-phone', '12345']) {
      expect(raw, isNot(contains(private)));
    }
    expect(storage.values.keys.single, 'tenant-a:$cart');
  });

  test('different requests are blocked; clearing is explicit and tenant/cart scoped', () async {
    final storage = _MemoryStorage();
    final a = SecureStorefrontCheckoutAttemptStore(storage: storage, namespace: 'tenant-a');
    final b = SecureStorefrontCheckoutAttemptStore(storage: storage, namespace: 'tenant-b');
    final key = await a.keyFor(cart, digest);
    final changed = checkoutInputFingerprint(input, 'ru');
    await expectLater(a.keyFor(cart, changed), throwsA(isA<CheckoutAttemptConflict>()));
    expect(await a.keyFor(cart, digest), key);
    expect(await b.keyFor(cart, changed), isNot(key));
    expect(await a.keyFor('another-cart', changed), isNot(key));
    await a.clear(cart);
    final replacement = await a.keyFor(cart, changed);
    expect(replacement, isNot(key));
    expect(await b.keyFor(cart, changed), isNot(replacement));
    expect(await a.keyFor('another-cart', changed), isNot(replacement));
  });

  test('recovery looks up an existing key without creating or replacing it', () async {
    final storage = _MemoryStorage();
    final store = SecureStorefrontCheckoutAttemptStore(storage: storage, namespace: 'tenant');
    expect(await store.contains(cart), isFalse);
    expect(await store.existing(cart, digest), isNull);
    expect(storage.values, isEmpty);
    final key = await store.keyFor(cart, digest);
    expect(await store.contains(cart.toUpperCase()), isTrue);
    expect(await store.existing(cart, digest), key);
    await expectLater(store.existing(cart, checkoutInputFingerprint(input, 'ru')), throwsA(isA<CheckoutAttemptConflict>()));
    expect(await store.existing(cart, digest), key);
    await store.clear(cart);
    expect(await store.contains(cart), isFalse);
    expect(await store.existing(cart, digest), isNull);
  });

  test('unavailable or corrupt storage never issues another proof', () async {
    final storage = _MemoryStorage();
    final store = SecureStorefrontCheckoutAttemptStore(storage: storage, namespace: 'tenant');
    await expectLater(store.keyFor('', digest), throwsA(isA<CheckoutAttemptUnavailable>()));
    await expectLater(store.keyFor(cart, 'invalid'), throwsA(isA<CheckoutAttemptUnavailable>()));
    storage.failRead = true;
    await expectLater(store.keyFor(cart, digest), throwsA(isA<CheckoutAttemptUnavailable>()));
    storage.failRead = false;
    storage.failWrite = true;
    await expectLater(store.keyFor(cart, digest), throwsA(isA<CheckoutAttemptUnavailable>()));
    expect(storage.values, isEmpty);
    storage.failWrite = false;
    final key = await store.keyFor(cart, digest);
    storage.failDelete = true;
    await expectLater(store.clear(cart), throwsA(isA<CheckoutAttemptUnavailable>()));
    expect(await store.keyFor(cart, digest), key);
    storage.failDelete = false;
    final storageKey = storage.values.keys.single;
    for (final invalid in ['{bad', 'null', '{}', jsonEncode({'key': '0000000000000000000000000000000000000000000000000000000000000000', 'fingerprint': digest}), jsonEncode({'key': key, 'fingerprint': 'invalid'})]) {
      storage.values[storageKey] = invalid;
      await expectLater(store.keyFor(cart, digest), throwsA(isA<CheckoutAttemptUnavailable>()));
      expect(storage.values[storageKey], invalid);
    }
  });
}

class _MemoryStorage implements SecureSessionStorage {
  final values = <String, String>{};
  bool failRead = false;
  bool failWrite = false;
  bool failDelete = false;
  @override
  Future<String?> read(String key) async {
    if (failRead) throw StateError('read failed');
    return values[key];
  }
  @override
  Future<void> write(String key, String value) async {
    if (failWrite) throw StateError('write failed');
    values[key] = value;
  }
  @override
  Future<void> delete(String key) async {
    if (failDelete) throw StateError('delete failed');
    values.remove(key);
  }
}
