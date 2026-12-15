import 'package:app_graphql/app_graphql.dart';
import 'package:test/test.dart';

import 'support/direct_access.dart';

void main() {
  test('projects only a direct grant and canonical non-nil identities', () {
    final projection = directAccessProjection(directToken());
    expect(projection?.sessionId, testSessionId);
    expect(projection?.userId, testUserId);
    expect(projection?.tenantId, testTenantId);
    expect(projection?.matches(const DirectAccessProjection(
      sessionId: testSessionId, userId: testUserId, tenantId: testTenantId)), isTrue);
    expect(projection?.matches(const DirectAccessProjection(
      sessionId: otherSessionId, userId: testUserId, tenantId: testTenantId)), isFalse);
    expect(projection?.matches(const DirectAccessProjection(
      sessionId: testSessionId, userId: otherUserId, tenantId: testTenantId)), isFalse);
    expect(projection?.matches(const DirectAccessProjection(
      sessionId: testSessionId, userId: testUserId, tenantId: otherTenantId)), isFalse);
    expect(projection?.matches(null), isFalse);
    expect(directAccessProjection(directToken(grantType: 'authorization_code')), isNull);
    expect(directAccessProjection(jwtWithClaims({
      'grant_type': 'direct', 'session_id': testSessionId, 'sub': testUserId, 'tenant_id': testTenantId,
    }))?.sessionId, testSessionId);
  });

  test('rejects malformed JWT shapes and noncanonical or missing identities', () {
    final invalid = <String>[
      '', 'opaque', 'header.payload.signature.extra', '.payload.signature',
      'header..signature', 'header.payload.', 'header.@@.signature',
      'header.${encodedJwtPart('not json')}.signature',
      jwtWithClaims({'grant_type': 'direct', 'sub': testUserId, 'tenant_id': testTenantId}),
      jwtWithClaims({'grant_type': 'direct', 'session_id': testSessionId, 'tenant_id': testTenantId}),
      jwtWithClaims({'grant_type': 'direct', 'session_id': testSessionId, 'sub': testUserId}),
      jwtWithClaims({'session_id': testSessionId, 'sub': testUserId, 'tenant_id': testTenantId}),
      directToken(sessionId: '00000000-0000-0000-0000-000000000000'),
      directToken(userId: '00000000-0000-0000-0000-000000000000'),
      directToken(tenantId: '00000000-0000-0000-0000-000000000000'),
      directToken(sessionId: 'AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA'),
      directToken(sessionId: '11111111111141118111111111111111'),
      directToken(sessionId: '$testSessionId\n'),
    ];
    for (final token in invalid) {
      expect(directAccessProjection(token), isNull, reason: token);
    }
  });

  test('a signature is not authenticated by the local projection', () {
    final token = directToken().split('.');
    expect(directAccessProjection('${token[0]}.${token[1]}.arbitrary')?.sessionId, testSessionId);
  });
}
