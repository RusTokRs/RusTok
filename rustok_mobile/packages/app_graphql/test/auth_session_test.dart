import 'package:app_graphql/app_graphql.dart';
import 'package:test/test.dart';

void main() {
  test('store only settles a current claimed revision once', () async {
    final store = InMemoryAuthSessionStore();
    const original = AuthSession(accessToken: 'old');
    const replacement = AuthSession(accessToken: 'new');
    await store.write(original);
    final snapshot = await store.readSnapshot();
    expect(await store.settleRefresh(snapshot.revision, replacement), isFalse);
    expect(await store.claimRefresh(snapshot.revision), RefreshClaim.acquired);
    expect(await store.claimRefresh(snapshot.revision), RefreshClaim.alreadyAttempted);
    expect(await store.settleRefresh(snapshot.revision, replacement), isTrue);
    expect(await store.settleRefresh(snapshot.revision, null), isFalse);
    expect(await store.claimRefresh(snapshot.revision), RefreshClaim.superseded);
    expect(await store.read(), same(replacement));
  });

  group('AuthSession', () {
    test('isExpiredAt returns false when expiresAt is null', () {
      const session = AuthSession(accessToken: 'token');
      expect(session.isExpiredAt(DateTime.utc(2026, 1, 1)), isFalse);
    });

    test('isExpiredAt returns true when now equals expiresAt', () {
      final expiresAt = DateTime.utc(2026, 1, 1, 0, 0, 0);
      final session = AuthSession(accessToken: 'token', expiresAt: expiresAt);
      expect(session.isExpiredAt(expiresAt), isTrue);
    });

    test('isExpiredAt returns true when now is after expiresAt', () {
      final expiresAt = DateTime.utc(2026, 1, 1, 0, 0, 0);
      final session = AuthSession(accessToken: 'token', expiresAt: expiresAt);
      expect(session.isExpiredAt(expiresAt.add(const Duration(seconds: 1))), isTrue);
    });
  });
}
