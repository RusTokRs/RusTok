import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';
import 'package:rustok_frontend_mobile/app_shell/storefront_context.dart';
import 'package:rustok_frontend_mobile/wiring/storefront_catalog_wiring.dart';

import 'support/storefront_memory_storage.dart';

void main() {
  const cart = '123e4567-e89b-12d3-a456-426614174000';
  const other = '123e4567-e89b-12d3-a456-426614174001';

  test('default provider securely restores a cart across instances and isolates tenants', () async {
    final storage = MemoryStorefrontStorage();
    final first = ProviderContainer(overrides: [storefrontSecureStorageProvider.overrideWithValue(storage),
      storefrontRuntimeContextProvider.overrideWithValue(const StorefrontRuntimeContext(
        serverBaseUrl: 'https://example.test', tenantSlug: 'acme', locale: 'en'))]);
    addTearDown(first.dispose);
    final store = first.read(storefrontCartIdStoreProvider);
    expect(store, isA<SecureStorefrontCartIdStore>());
    await first.read(storefrontCartIdReadyProvider.future);
    expect(store.read(), isNull);
    await store.write('  $cart  ');
    expect(storage.values[storefrontCartStorageKey('acme')], jsonEncode({'cartId': cart}));
    expect(storage.values.keys, [storefrontCartStorageKey('acme')]);

    final second = ProviderContainer(overrides: [storefrontSecureStorageProvider.overrideWithValue(storage),
      storefrontRuntimeContextProvider.overrideWithValue(const StorefrontRuntimeContext(
        serverBaseUrl: 'https://example.test', tenantSlug: 'acme', locale: 'ru'))]);
    addTearDown(second.dispose);
    final restored = second.read(storefrontCartIdStoreProvider);
    expect(restored.read(), isNull);
    await second.read(storefrontCartIdReadyProvider.future);
    expect(restored.read(), cart);

    final separate = ProviderContainer(overrides: [storefrontSecureStorageProvider.overrideWithValue(storage),
      storefrontRuntimeContextProvider.overrideWithValue(const StorefrontRuntimeContext(
        serverBaseUrl: 'https://example.test', tenantSlug: 'other', locale: 'en'))]);
    addTearDown(separate.dispose);
    final otherStore = separate.read(storefrontCartIdStoreProvider);
    await otherStore.ready();
    expect(otherStore.read(), isNull);
    await otherStore.write(other);
    expect(store.read(), cart);
    expect(storefrontCartStorageKey('tenant with/slash'), isNot(storefrontCartStorageKey('tenant with%2Fslash')));
  });

  test('a saved ID takes precedence and a persisted tombstone prevents reseeding', () async {
    final storage = MemoryStorefrontStorage();
    const key = 'tenant';
    final initial = SecureStorefrontCartIdStore(storage: storage, key: key, initialCartId: cart);
    await initial.ready();
    expect(initial.read(), cart);
    expect(storage.values[key], jsonEncode({'cartId': cart}));
    final changed = SecureStorefrontCartIdStore(storage: storage, key: key, initialCartId: other);
    await changed.ready();
    expect(changed.read(), cart);
    await changed.clear();
    expect(storage.values[key], jsonEncode({'cartId': null}));
    final restarted = SecureStorefrontCartIdStore(storage: storage, key: key, initialCartId: other);
    await restarted.ready();
    expect(restarted.read(), isNull);
    await restarted.write('   ');
    expect(storage.values[key], jsonEncode({'cartId': null}));
  });

  test('hydration and writes are single-flight and conditional clear cannot erase a replacement', () async {
    final storage = MemoryStorefrontStorage();
    final gate = Completer<void>();
    storage.gates['tenant'] = gate;
    storage.values['tenant'] = jsonEncode({'cartId': cart});
    final store = SecureStorefrontCartIdStore(storage: storage, key: 'tenant');
    final hydration = store.ready();
    final again = store.ready();
    expect(store.read(), isNull);
    expect(storage.reads, ['tenant']);
    gate.complete();
    await Future.wait([hydration, again]);
    expect(store.read(), cart);
    final writes = [store.write(other), store.clearIfMatches(cart.toUpperCase()), store.ready()];
    await Future.wait(writes);
    expect(store.read(), other);
    expect(storage.values['tenant'], jsonEncode({'cartId': other}));
    await store.clearIfMatches(other.toUpperCase());
    expect(store.read(), isNull);
    expect(storage.values['tenant'], jsonEncode({'cartId': null}));
  });

  test('storage failures and malformed values are not treated as an empty cart', () async {
    final storage = MemoryStorefrontStorage()..failRead = true;
    final store = SecureStorefrontCartIdStore(storage: storage, key: 'tenant', initialCartId: cart);
    await expectLater(store.ready(), throwsStateError);
    expect(store.read(), isNull);
    expect(storage.values, isEmpty);
    storage.failRead = false;
    storage.failWrite = true;
    await expectLater(store.ready(), throwsStateError);
    expect(storage.values, isEmpty);
    storage.failWrite = false;
    await store.ready();
    expect(store.read(), cart);
    storage.failWrite = true;
    await expectLater(store.write(other), throwsStateError);
    await expectLater(store.clear(), throwsStateError);
    expect(store.read(), cart);
    expect(storage.values['tenant'], jsonEncode({'cartId': cart}));
    storage.failWrite = false;
    for (final invalid in ['{bad', 'null', '{}', jsonEncode({'cartId': 7}), jsonEncode({'cartId': ''})]) {
      storage.values['tenant'] = invalid;
      final corrupt = SecureStorefrontCartIdStore(storage: storage, key: 'tenant', initialCartId: other);
      await expectLater(corrupt.ready(), throwsFormatException);
      expect(corrupt.read(), isNull);
      expect(storage.values['tenant'], invalid);
    }
  });

  test('explicit file persistence remains tenant-scoped and remembers clearing', () async {
    final directory = await Directory.systemTemp.createTemp('rustok-cart-test-');
    addTearDown(() => directory.delete(recursive: true));
    final file = File('${directory.path}/cart.json');
    final storage = MemoryStorefrontStorage();
    final container = ProviderContainer(overrides: [storefrontSecureStorageProvider.overrideWithValue(storage),
      storefrontRuntimeContextProvider.overrideWithValue(StorefrontRuntimeContext(serverBaseUrl: 'https://example.test',
        tenantSlug: 'acme', locale: 'en', cartId: cart, cartIdFilePath: file.path))]);
    addTearDown(container.dispose);
    final store = container.read(storefrontCartIdStoreProvider);
    expect(store, isA<DurableStorefrontCartIdStore>());
    await store.ready();
    expect(store.read(), cart);
    expect(storage.reads, isEmpty);
    await store.write(other);
    expect(store.read(), other);
    await store.clearIfMatches(cart);
    expect(store.read(), other);
    await store.clearIfMatches(other.toUpperCase());
    expect(store.read(), isNull);
    final recreated = DurableStorefrontCartIdStore(persistence: FileStorefrontCartIdPersistence(file, initialCartId: cart),
      key: storefrontCartStorageKey('acme'));
    await recreated.ready();
    expect(recreated.read(), isNull);
    expect(jsonDecode(file.readAsStringSync()), {storefrontCartStorageKey('acme'): ''});
  });
}
