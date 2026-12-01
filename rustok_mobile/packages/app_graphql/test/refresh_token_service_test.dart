import 'package:app_graphql/app_graphql.dart';
import 'package:graphql/client.dart';
import 'package:test/test.dart';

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
    expect(requests.first.variables, requests.last.variables);
    expect(requests.first.variables['refreshToken'], 'original');
  });

  test('ambiguous failure never starts a third operation on the same token', () async {
    final requests = <Request>[];
    final service = serviceWith(requests, (_) => error('INTERNAL_ERROR'));
    await expectLater(service.refresh(session), throwsA(isA<RefreshUnconfirmed>()));
    await expectLater(service.refresh(session), throwsA(isA<RefreshUnconfirmed>()));
    expect(requests, hasLength(2));
  });

  test('conflict does not retry or report a confirmed invalid session', () async {
    final requests = <Request>[];
    final service = serviceWith(requests, (_) => error('CONFLICT'));
    await expectLater(service.refresh(session), throwsA(isA<RefreshUnconfirmed>()));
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
}
