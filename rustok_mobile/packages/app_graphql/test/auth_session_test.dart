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
    expect((await store.readSnapshot()).refreshClaimed, isTrue);
    expect(await store.claimRefresh(snapshot.revision), RefreshClaim.alreadyAttempted);
    expect(await store.settleRefresh(snapshot.revision, replacement), isTrue);
    expect((await store.readSnapshot()).refreshClaimed, isFalse);
    expect(await store.settleRefresh(snapshot.revision, null), isFalse);
    expect(await store.claimRefresh(snapshot.revision), RefreshClaim.superseded);
    expect(await store.read(), same(replacement));
  });

  test('conditional clear preserves replacements and supersedes a matching refresh claim', () async {
    final store = InMemoryAuthSessionStore();
    const original = AuthSession(accessToken: 'access', refreshToken: 'refresh');
    const replacement = AuthSession(accessToken: 'access', refreshToken: 'replacement');
    await store.write(original);
    final revision = (await store.readSnapshot()).revision;
    expect(await store.clearIfCurrentSession(replacement), isFalse);
    expect((await store.readSnapshot()).revision, revision);
    expect(await store.claimRefresh(revision), RefreshClaim.acquired);
    expect(await store.clearIfCurrentSession(original), isTrue);
    expect(await store.clearIfCurrentSession(original), isFalse);
    expect(await store.settleRefresh(revision, replacement), isFalse);
    expect(await store.read(), isNull);
    await store.write(replacement);
    expect(await store.clearIfCurrentSession(original), isFalse);
    expect(await store.read(), same(replacement));
  });

  group('AuthSession', () {
    test('credential matching compares expiry instants, not time zone objects', () {
      final local = DateTime(2026, 1, 1, 12);
      final utc = local.toUtc();
      expect(AuthSession(accessToken: 'a', refreshToken: 'r', expiresAt: local)
        .hasSameCredentials(AuthSession(accessToken: 'a', refreshToken: 'r', expiresAt: utc)), isTrue);
      expect(AuthSession(accessToken: 'a', refreshToken: 'r', expiresAt: local)
        .hasSameCredentials(AuthSession(accessToken: 'a', refreshToken: 'other', expiresAt: utc)), isFalse);
    });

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
