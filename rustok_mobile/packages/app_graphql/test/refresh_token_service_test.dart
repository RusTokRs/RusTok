import 'package:app_graphql/app_graphql.dart';
import 'package:graphql/client.dart';
import 'package:test/test.dart';

import 'support/direct_access.dart';

void main() {
  const session = AuthSession(accessToken: 'old', refreshToken: 'original');
  const success = <String, dynamic>{
    'refreshToken': {
      '__typename': 'AuthPayload',
      'accessToken': 'new',
      'refreshToken': 'successor',
      'expiresIn': 900,
    },
  };

  GraphQlRefreshTokenService serviceWith(
    List<Request> requests,
    Response Function(int) response,
  ) {
    final link = Link.function((request, [forward]) {
      requests.add(request);
      return Stream.value(response(requests.length));
    });
    return GraphQlRefreshTokenService(
      client: GraphQLClient(cache: GraphQLCache(), link: link),
    );
  }

  Response error(String code) => Response(
    errors: [GraphQLError(message: 'failure', extensions: {'code': code})],
    response: const {},
  );

  test('ambiguous commit retries the exact operation once', () async {
    final requests = <Request>[];
    final service = serviceWith(requests, (call) =>
        call == 1 ? error('INTERNAL_ERROR') : Response(data: success, response: success));
    final result = await service.refresh(session);
    expect(result?.refreshToken, 'successor');
    expect(requests, hasLength(2));
    String? proof(Request request) =>
        request.context.entry<HttpLinkHeaders>()?.headers['x-rustok-refresh-retry-key'];
    expect(proof(requests.first), matches(RegExp(r'^[0-9a-f]{64}$')));
    expect(proof(requests.first), isNot(List.filled(64, '0').join()));
    expect(proof(requests.last), proof(requests.first));
    expect(requests.first.context.entry<HttpLinkHeaders>()?.headers.containsKey(rustokExpectedSessionIdHeader), isFalse);
    expect(requests.first.variables, requests.last.variables);
    expect(requests.first.variables['refreshToken'], 'original');
  });

  test('ambiguous failure never starts a third operation on the same token', () async {
    final requests = <Request>[];
    final service = serviceWith(requests, (_) => error('INTERNAL_ERROR'));
    await expectLater(service.refresh(session), throwsA(isA<RefreshUnconfirmed>().having((error) => error.session, 'session', same(session))));
    await expectLater(service.refresh(session), throwsA(isA<RefreshUnconfirmed>().having((error) => error.session, 'session', same(session))));
    expect(requests, hasLength(2));
  });

  test('conflict does not retry or report a confirmed invalid session', () async {
    final requests = <Request>[];
    final service = serviceWith(requests, (_) => error('CONFLICT'));
    await expectLater(service.refresh(session), throwsA(isA<RefreshUnconfirmed>().having((error) => error.session, 'session', same(session))));
    expect(requests, hasLength(1));
  });

  test('confirmed invalid session returns null without retry', () async {
    final requests = <Request>[];
    final service = serviceWith(requests, (_) => error('UNAUTHENTICATED'));
    expect(await service.refresh(session), isNull);
    expect(requests, hasLength(1));
  });

  test('missing successor never falls back to the spent credential', () async {
    final requests = <Request>[];
    final service = serviceWith(requests, (_) => Response(
      data: const {'refreshToken': {'accessToken': 'new', 'expiresIn': 900}},
      response: const {},
    ));
    await expectLater(service.refresh(session), throwsA(isA<RefreshUnconfirmed>()));
    expect(requests, hasLength(2));
  });

  test('binds both attempts to the projected session and preserves the proof', () async {
    final requests = <Request>[];
    final current = AuthSession(accessToken: jwtWithClaims({
      'grant_type': 'direct', 'session_id': testSessionId, 'sub': testUserId, 'tenant_id': testTenantId,
    }), refreshToken: 'original');
    final next = directToken(nonce: 'next');
    final service = serviceWith(requests, (call) {
      if (call == 1) return error('INTERNAL_ERROR');
      return Response(data: {'refreshToken': {'accessToken': next, 'refreshToken': 'successor', 'expiresIn': 900}}, response: const {});
    });
    expect((await service.refresh(current))?.accessToken, next);
    expect(requests, hasLength(2));
    for (final request in requests) {
      final headers = request.context.entry<HttpLinkHeaders>()!.headers;
      expect(headers[rustokExpectedSessionIdHeader], testSessionId);
    }
    expect(requests.first.context.entry<HttpLinkHeaders>()?.headers['x-rustok-refresh-retry-key'],
      requests.last.context.entry<HttpLinkHeaders>()?.headers['x-rustok-refresh-retry-key']);
  });

  test('a different tenant, subject or session is not retried or published', () async {
    final current = AuthSession(accessToken: directToken(), refreshToken: 'original');
    for (final token in [
      directToken(tenantId: otherTenantId, nonce: 'next'),
      directToken(userId: otherUserId, nonce: 'next'),
      directToken(sessionId: otherSessionId, nonce: 'next'),
      'opaque', 'header.payload.signature',
    ]) {
      final requests = <Request>[];
      final service = serviceWith(requests, (_) => Response(data: {
        'refreshToken': {'accessToken': token, 'refreshToken': 'successor', 'expiresIn': 900},
      }, response: const {}));
      await expectLater(service.refresh(current), throwsA(isA<RefreshUnconfirmed>()
        .having((error) => error.session, 'session', same(current))));
      expect(requests, hasLength(1));
    }
  });

  test('a malformed JWT-shaped current token fails before network I/O', () async {
    final requests = <Request>[];
    final service = serviceWith(requests, (_) => Response(data: success, response: success));
    for (final token in ['header.payload.signature', directToken(grantType: 'client_credentials')]) {
      final current = AuthSession(accessToken: token, refreshToken: 'original');
      await expectLater(service.refresh(current), throwsA(isA<RefreshUnconfirmed>()));
    }
    expect(requests, isEmpty);
  });

  test('blank credentials are absent or malformed, never a fallback', () async {
    final requests = <Request>[];
    final service = serviceWith(requests, (_) => Response(data: const {
      'refreshToken': {'accessToken': ' ', 'refreshToken': 'successor', 'expiresIn': 900},
    }, response: const {}));
    expect(await service.refresh(const AuthSession(accessToken: 'old', refreshToken: ' ')), isNull);
    expect(requests, isEmpty);
    await expectLater(service.refresh(session), throwsA(isA<RefreshUnconfirmed>()));
    expect(requests, hasLength(2));
  });
}
