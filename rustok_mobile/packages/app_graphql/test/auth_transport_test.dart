import 'package:app_graphql/app_graphql.dart';
import 'package:graphql/client.dart';
import 'package:test/test.dart';

void main() {
  Request request({Context context = const Context()}) => Request(
    operation: Operation(document: gql('query Probe { health }')), context: context);

  test('HTTP 401 is distinct from GraphQL errors and other transport failures', () {
    final unauthorized = OperationException(linkException: const ServerException(statusCode: 401));
    expect(isGraphQlHttpUnauthorized(unauthorized), isTrue);
    expect(isGraphQlHttpUnauthorized(const ServerException(statusCode: 401)), isTrue);
    expect(isGraphQlHttpUnauthorized(OperationException(linkException: const ServerException(statusCode: 403))), isFalse);
    expect(isGraphQlHttpUnauthorized(OperationException(linkException: const ServerException(statusCode: 500))), isFalse);
    expect(isGraphQlHttpUnauthorized(OperationException(graphqlErrors: [
      GraphQLError(message: 'denied', extensions: {'code': 'UNAUTHENTICATED'}),
    ])), isFalse);
    expect(isGraphQlHttpUnauthorized(OperationException(linkException: const ServerException(statusCode: 401),
      graphqlErrors: [GraphQLError(message: 'mixed')])), isFalse);
    expect(isGraphQlHttpUnauthorized(ServerException(statusCode: 401, parsedResponse: Response(
      errors: [const GraphQLError(message: 'mixed')], response: const {}))), isFalse);
    expect(isGraphQlHttpUnauthorized(const ServerException(statusCode: 401, parsedResponse:
      Response(data: {'me': null}, response: {}))), isFalse);
    expect(isGraphQlHttpUnauthorized(const ServerException(statusCode: 401, parsedResponse:
      Response(response: {'code': 'unauthorized'}))), isTrue);
    expect(isGraphQlHttpUnauthorized(StateError('network')), isFalse);
  });

  test('explicit recovered bearer wins over the static client bearer', () async {
    final headers = <String, String>{};
    var calls = 0;
    final link = GraphQlAuthLink(getToken: () { calls++; return 'Bearer static'; }).concat(
      Link.function((request, [forward]) {
        headers.addAll(request.context.entry<HttpLinkHeaders>()?.headers ?? const {});
        return Stream.value(const Response(response: {}));
      }),
    );
    await link.request(request(context: graphQlBearerContext('recovered'))).first;
    expect(headers['Authorization'], 'Bearer recovered');
    expect(calls, 0);
  });

  test('static bearer is added only when no case-insensitive override exists', () async {
    final seen = <Map<String, String>>[];
    final link = GraphQlAuthLink(getToken: () => 'Bearer static').concat(
      Link.function((request, [forward]) {
        seen.add(request.context.entry<HttpLinkHeaders>()?.headers ?? const {});
        return Stream.value(const Response(response: {}));
      }),
    );
    await link.request(request()).first;
    await link.request(request(context: Context.fromList([
      HttpLinkHeaders(headers: {'authorization': 'Bearer override', 'x-proof': 'value'}),
    ]))).first;
    await link.request(request(context: Context.fromList([
      HttpLinkHeaders(headers: {'x-proof': 'other'}),
    ]))).first;
    expect(seen.first['Authorization'], 'Bearer static');
    expect(seen[1]['authorization'], 'Bearer override');
    expect(seen[1]['Authorization'], isNull);
    expect(seen[1]['x-proof'], 'value');
    expect(seen.last['Authorization'], 'Bearer static');
    expect(seen.last['x-proof'], 'other');
  });

  test('invalid recovered bearer is never added to a request', () {
    expect(() => graphQlBearerContext(' '), throwsFormatException);
  });
}
