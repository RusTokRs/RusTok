import 'package:app_graphql/app_graphql.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:app_storage/app_storage.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';

void main() {
  const first = AuthSession(accessToken: 'first', refreshToken: 'refresh');
  const second = AuthSession(accessToken: 'second', refreshToken: 'other');

  test('persists sessions and refresh claims across store instances', () async {
    final storage = _MemoryStorage();
    final firstStore = SecureAuthSessionStore(storage: storage, key: 'tenant-a');
    await firstStore.write(first);
    final revision = (await firstStore.readSnapshot()).revision;
    expect(await firstStore.claimRefresh(revision), RefreshClaim.acquired);
    expect((await firstStore.readSnapshot()).refreshClaimed, isTrue);
    final recreated = SecureAuthSessionStore(storage: storage, key: 'tenant-a');
    expect((await recreated.read())?.accessToken, 'first');
    expect(await recreated.claimRefresh(revision), RefreshClaim.alreadyAttempted);
    expect(await recreated.settleRefresh(revision, second), isTrue);
    expect((await recreated.readSnapshot()).revision, revision + 1);
    expect((await recreated.readSnapshot()).refreshClaimed, isFalse);
    expect((await recreated.read())?.accessToken, 'second');
  });

  test('logout and reinsert supersede a pending refresh revision', () async {
    final storage = _MemoryStorage();
    final store = SecureAuthSessionStore(storage: storage, key: 'tenant-a');
    await store.write(first);
    final revision = (await store.readSnapshot()).revision;
    expect(await store.claimRefresh(revision), RefreshClaim.acquired);
    await store.clear();
    await store.write(first);
    expect(await store.settleRefresh(revision, second), isFalse);
    expect((await store.read())?.accessToken, 'first');
    expect((await store.readSnapshot()).revision, greaterThan(revision));
  });

  test('conditional clear is durable and does not clear a replacement', () async {
    final storage = _MemoryStorage();
    final store = SecureAuthSessionStore(storage: storage, key: 'tenant-a');
    final expiry = DateTime(2026, 1, 1, 12);
    final original = AuthSession(accessToken: 'access', refreshToken: 'refresh', expiresAt: expiry);
    final replacement = AuthSession(accessToken: 'access', refreshToken: 'replacement', expiresAt: expiry);
    await store.write(original);
    final revision = (await store.readSnapshot()).revision;
    expect(await store.claimRefresh(revision), RefreshClaim.acquired);
    expect(await store.clearIfCurrentSession(replacement), isFalse);
    expect((await store.readSnapshot()).revision, revision);
    final recreated = SecureAuthSessionStore(storage: storage, key: 'tenant-a');
    expect(await recreated.clearIfCurrentSession(original), isTrue);
    expect(await store.settleRefresh(revision, replacement), isFalse);
    expect(await store.read(), isNull);
    await store.write(replacement);
    expect(await recreated.clearIfCurrentSession(original), isFalse);
    expect((await store.read())?.refreshToken, 'replacement');
  });

  test('keys are isolated and invalid durable data is not silently cleared', () async {
    final storage = _MemoryStorage();
    final a = SecureAuthSessionStore(storage: storage, key: 'tenant-a');
    final b = SecureAuthSessionStore(storage: storage, key: 'tenant-b');
    await a.write(first);
    expect(await b.read(), isNull);
    storage.values['tenant-b'] = '{invalid';
    await expectLater(b.read(), throwsFormatException);
  });
}

class _MemoryStorage implements SecureValueStore {
  final values = <String, String>{};
  @override
  Future<String?> read(String key) async => values[key];
  @override
  Future<void> write(String key, String value) async { values[key] = value; }
  @override
  Future<void> delete(String key) async { values.remove(key); }
}
