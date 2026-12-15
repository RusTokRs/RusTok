import 'dart:async';

import 'auth_session_store.dart';

Duration? authSessionExpiryDelay(AuthSession? session, {DateTime? now}) {
  final expiry = session?.expiresAt;
  if (expiry == null) return null;
  final remaining = expiry.difference(now ?? DateTime.now());
  return remaining > Duration.zero ? remaining : null;
}

// Native timers support large delays; web timers can overflow after about
// 24 days. Rearm long-lived sessions and round up to avoid a pre-expiry tick.
const _maxTimerDelay = Duration(days: 7);

Duration? authSessionTimerDelay(AuthSession? session, {DateTime? now}) {
  final remaining = authSessionExpiryDelay(session, now: now);
  if (remaining == null) return null;
  if (remaining > _maxTimerDelay) return _maxTimerDelay;
  final extra = remaining.inMicroseconds % Duration.microsecondsPerMillisecond == 0 ? 0 : 1;
  return Duration(milliseconds: remaining.inMilliseconds + extra);
}

/// The host invalidates its session provider when the access token expires.
/// Expired sessions are resolved by the manager; no zero-delay timer loop.
Timer? scheduleAuthSessionExpiry(AuthSession? session, void Function() onExpired) {
  final delay = authSessionTimerDelay(session);
  return delay == null ? null : Timer(delay, onExpired);
}
