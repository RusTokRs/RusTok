import 'package:app_graphql/app_graphql.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:graphql/client.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';

void main() {
  GraphQlAuthRepository repository(Response response) => GraphQlAuthRepository(
    GraphQLClient(cache: GraphQLCache(), link: Link.function((request, [forward]) => Stream.value(response))),
  );
  Response error(String code) => Response(errors: [GraphQLError(message: 'failure', extensions: {'code': code})],
    response: const <String, dynamic>{});

  test('logout is idempotent only for explicit unauthenticated GraphQL errors', () async {
    await expectLater(repository(error('UNAUTHENTICATED')).signOut(), completes);
    await expectLater(repository(error('INTERNAL_ERROR')).signOut(), throwsA(isA<OperationException>()));
    await expectLater(repository(Response(data: const {'logout': {'success': false}}, response: const {})).signOut(), throwsFormatException);
    await expectLater(repository(Response(data: const {'logout': {'success': true}}, response: const {})).signOut(), completes);
  });

  test('mixed GraphQL errors and link failures are not treated as signed out', () async {
    final mixed = Response(errors: [GraphQLError(message: 'one', extensions: {'code': 'UNAUTHENTICATED'}),
      GraphQLError(message: 'two', extensions: {'code': 'INTERNAL_ERROR'})], response: const {});
    await expectLater(repository(mixed).signOut(), throwsA(isA<OperationException>()));
    final link = Link.function((request, [forward]) => Stream<Response>.error(Exception('network')));
    final client = GraphQLClient(cache: GraphQLCache(), link: link);
    OperationException? transport;
    try { await GraphQlAuthRepository(client).signIn('user@example.com', 'secret'); }
    on OperationException catch (error) { transport = error; }
    expect(transport?.linkException, isNotNull);
    expect(authFailure(transport), isNull);
    expect(authFailure(OperationException(linkException: transport!.linkException,
      graphqlErrors: [GraphQLError(message: 'denied', extensions: {'code': 'UNAUTHENTICATED'})])), isNull);
    await expectLater(GraphQlAuthRepository(client).signOut(), throwsA(anything));
  });

  test('only consistent owner codes classify sign-in and current-user errors', () async {
    for (final entry in <String, AuthFailureKind>{
      'UNAUTHENTICATED': AuthFailureKind.unauthenticated,
      'BAD_USER_INPUT': AuthFailureKind.invalidInput,
      'PERMISSION_DENIED': AuthFailureKind.permissionDenied,
      'CONFLICT': AuthFailureKind.conflict,
      'AUTH_RATE_LIMITED': AuthFailureKind.rateLimited,
      'AUTH_RATE_LIMIT_BACKEND_UNAVAILABLE': AuthFailureKind.unavailable,
      'INTERNAL_ERROR': AuthFailureKind.unavailable,
      'INTERNAL_SERVER_ERROR': AuthFailureKind.unavailable,
      'NOT_FOUND': AuthFailureKind.unavailable,
    }.entries) {
      await expectLater(repository(error(entry.key)).signIn('user@example.com', 'secret'),
        throwsA(isA<AuthFailure>().having((failure) => failure.kind, 'kind', entry.value)));
      await expectLater(repository(error(entry.key)).currentEmail(),
        throwsA(isA<AuthFailure>().having((failure) => failure.kind, 'kind', entry.value)));
    }
    final unknown = Response(errors: [GraphQLError(message: 'UNAUTHENTICATED', extensions: {'code': 'UNKNOWN'})], response: const {});
    await expectLater(repository(unknown).signIn('user@example.com', 'secret'), throwsA(isA<OperationException>()));
    final mixed = OperationException(graphqlErrors: [
      GraphQLError(message: 'a', extensions: {'code': 'UNAUTHENTICATED'}),
      GraphQLError(message: 'b', extensions: {'code': 'INTERNAL_ERROR'}),
    ]);
    expect(authFailure(mixed), isNull);
    expect(authFailure(OperationException(graphqlErrors: [GraphQLError(message: 'UNAUTHENTICATED')])), isNull);
    expect(authFailure(const AuthFailure(AuthFailureKind.rateLimited, retryAfter: 5))?.retryAfter, 5);
  });

  test('rate limit retry hints are numeric, bounded and unambiguous', () {
    GraphQLError failure(Object? retryAfter) => GraphQLError(message: 'retry', extensions: {'code': 'AUTH_RATE_LIMITED', 'retryAfter': retryAfter});
    int? hint(List<GraphQLError> errors) => authFailure(OperationException(graphqlErrors: errors))?.retryAfter;
    expect(hint([failure(42)]), 42);
    expect(hint([failure(31536000)]), 31536000);
    expect(hint([failure(0)]), isNull);
    expect(hint([failure(-1)]), isNull);
    expect(hint([failure('42')]), isNull);
    expect(hint([failure(31536001)]), isNull);
    expect(hint([failure(42), failure(42)]), 42);
    expect(hint([failure(42), failure(43)]), isNull);
  });

  test('current user retry can carry an explicitly recovered bearer', () async {
    final headers = <String?>[];
    final client = GraphQLClient(cache: GraphQLCache(), link: Link.function((request, [forward]) {
      headers.add(request.context.entry<HttpLinkHeaders>()?.headers['Authorization']);
      return Stream.value(const Response(data: {'me': {'id': '1', 'email': 'user@example.com'}}, response: {}));
    }));
    expect(await GraphQlAuthRepository(client).currentEmail(accessToken: 'recovered'), 'user@example.com');
    expect(headers, ['Bearer recovered']);
  });

  test('logout bearer overrides the client bearer and never defaults to a different target', () async {
    final headers = <String?>[];
    final link = GraphQlAuthLink(getToken: () => 'Bearer replacement').concat(Link.function((request, [forward]) {
      headers.add(request.context.entry<HttpLinkHeaders>()?.headers['Authorization']);
      return Stream.value(const Response(data: {'logout': {'success': true}}, response: {}));
    }));
    final repository = GraphQlAuthRepository(GraphQLClient(cache: GraphQLCache(), link: link));
    await repository.signOut(accessToken: 'target');
    await repository.signOut();
    await expectLater(repository.signOut(accessToken: ' '), throwsFormatException);
    expect(headers, ['Bearer target', 'Bearer replacement']);
  });

  test('sign-in validates its response and uses the separate public client', () async {
    final requests = <String>[];
    GraphQLClient client(String name, Response response) => GraphQLClient(cache: GraphQLCache(), link: Link.function((request, [forward]) {
      requests.add(name);
      return Stream.value(response);
    }));
    final authenticated = client('private', Response(data: const {'me': {'id': '1', 'email': 'user@example.com'}}, response: const {}));
    final public = client('public', Response(data: const {'signIn': {'accessToken': 'access', 'refreshToken': 'refresh', 'expiresIn': 60}}, response: const {}));
    final auth = GraphQlAuthRepository(authenticated, publicClient: public);
    final session = await auth.signIn(' user@example.com ', ' secret ');
    expect(session.accessToken, 'access');
    expect(session.refreshToken, 'refresh');
    expect(session.expiresAt, isNotNull);
    expect(await auth.currentEmail(), 'user@example.com');
    expect(requests, ['public', 'private']);
    await expectLater(auth.signIn(' ', 'secret'), throwsFormatException);
    await expectLater(repository(Response(data: const {'signIn': {'accessToken': 'access', 'refreshToken': 'refresh', 'expiresIn': 0}}, response: const {}))
      .signIn('user@example.com', 'secret'), throwsFormatException);
    await expectLater(repository(Response(data: const {'me': null}, response: const {})).currentEmail(), throwsFormatException);
  });
}
