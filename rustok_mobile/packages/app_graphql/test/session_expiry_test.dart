import 'package:app_graphql/app_graphql.dart';
import 'package:test/test.dart';

void main() {
  final now = DateTime.utc(2026, 1, 1, 12);

  test('expiry delay is exact and never schedules an expired session', () {
    expect(authSessionExpiryDelay(null, now: now), isNull);
    expect(authSessionExpiryDelay(const AuthSession(accessToken: 'token'), now: now), isNull);
    expect(authSessionExpiryDelay(AuthSession(accessToken: 'token', expiresAt: now), now: now), isNull);
    expect(authSessionExpiryDelay(AuthSession(accessToken: 'token', expiresAt: now.subtract(const Duration(seconds: 1))), now: now), isNull);
    expect(authSessionExpiryDelay(AuthSession(accessToken: 'token', expiresAt: now.add(const Duration(seconds: 42))), now: now),
      const Duration(seconds: 42));
  });

  test('timer re-arms long sessions and never fires before a fractional expiry', () {
    expect(authSessionTimerDelay(AuthSession(accessToken: 'token', expiresAt: now.add(const Duration(days: 30))), now: now),
      const Duration(days: 7));
    expect(authSessionTimerDelay(AuthSession(accessToken: 'token', expiresAt: now.add(const Duration(microseconds: 1500))), now: now),
      const Duration(milliseconds: 2));
    expect(authSessionTimerDelay(AuthSession(accessToken: 'token', expiresAt: now.add(const Duration(milliseconds: 2))), now: now),
      const Duration(milliseconds: 2));
    expect(authSessionTimerDelay(AuthSession(accessToken: 'token', expiresAt: now), now: now), isNull);
  });
}
