import 'dart:convert';

const rustokExpectedSessionIdHeader = 'x-rustok-expected-session-id';

final _base64UrlPart = RegExp(r'^[A-Za-z0-9_-]+$');
final _canonicalUuid = RegExp(r'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$');
const _nilUuid = '00000000-0000-0000-0000-000000000000';

/// Local consistency evidence only. The backend still authenticates the JWT,
/// verifies its signature/expiry and checks live session and tenant authority.
class DirectAccessProjection {
  const DirectAccessProjection({required this.sessionId, required this.userId, required this.tenantId});

  final String sessionId;
  final String userId;
  final String tenantId;

  bool matches(DirectAccessProjection? other) => other != null &&
      sessionId == other.sessionId && userId == other.userId && tenantId == other.tenantId;
}

bool _canonicalId(Object? value) => value is String && value.length == 36 &&
    value != _nilUuid && _canonicalUuid.hasMatch(value);

bool _encodedPart(String value) => value.isNotEmpty && _base64UrlPart.hasMatch(value) &&
    _base64UrlPart.matchAsPrefix(value)?.end == value.length;

/// Extract the direct grant's stable lineage from an access JWT without
/// authenticating it. Opaque access tokens have no local projection.
DirectAccessProjection? directAccessProjection(String token) {
  final parts = token.split('.');
  if (parts.length != 3 || parts.any((part) => !_encodedPart(part))) return null;
  try {
    final payload = jsonDecode(utf8.decode(base64Url.decode(base64Url.normalize(parts[1]))));
    if (payload is! Map<String, dynamic> || payload['grant_type'] != 'direct') return null;
    final session = payload['session_id'];
    final user = payload['sub'];
    final tenant = payload['tenant_id'];
    if (!_canonicalId(session) || !_canonicalId(user) || !_canonicalId(tenant)) return null;
    return DirectAccessProjection(sessionId: session as String, userId: user as String, tenantId: tenant as String);
  } catch (_) {
    return null;
  }
}
