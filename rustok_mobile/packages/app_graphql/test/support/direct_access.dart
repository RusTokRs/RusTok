import 'dart:convert';

const testSessionId = '11111111-1111-4111-8111-111111111111';
const testUserId = '22222222-2222-4222-8222-222222222222';
const testTenantId = '33333333-3333-4333-8333-333333333333';
const otherSessionId = '44444444-4444-4444-8444-444444444444';
const otherUserId = '55555555-5555-4555-8555-555555555555';
const otherTenantId = '66666666-6666-4666-8666-666666666666';

String encodedJwtPart(String value) => base64Url.encode(utf8.encode(value)).replaceAll('=', '');

String jwtWithClaims(Map<String, dynamic> claims) =>
    '${encodedJwtPart('{"alg":"RS256"}')}.${encodedJwtPart(jsonEncode(claims))}.${encodedJwtPart('signature')}';

String directToken({
  String sessionId = testSessionId,
  String userId = testUserId,
  String tenantId = testTenantId,
  String grantType = 'direct',
  String nonce = 'first',
}) => jwtWithClaims({
  'grant_type': grantType,
  'session_id': sessionId,
  'sub': userId,
  'tenant_id': tenantId,
  'direct_nonce': nonce,
});
