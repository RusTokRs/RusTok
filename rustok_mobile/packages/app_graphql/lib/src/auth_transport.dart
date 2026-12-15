import 'dart:async';

import 'package:graphql/client.dart';

/// HTTP 401 is explicit bearer rejection at the RusTok ingress. GraphQL
/// UNAUTHENTICATED, mixed errors and transport failures have separate semantics.
bool isGraphQlHttpUnauthorized(Object? error) {
  if (error is OperationException) {
    if (error.graphqlErrors.isNotEmpty) return false;
    return _unauthorizedStatus(error.linkException);
  }
  return _unauthorizedStatus(error);
}

bool _unauthorizedStatus(Object? error) =>
    error is ServerException && error.statusCode == 401 &&
    !(error.parsedResponse?.errors?.isNotEmpty ?? false) &&
    error.parsedResponse?.data == null;

/// Use only for an HTTP read retry whose access token was explicitly recovered.
/// The default client auth link preserves this header instead of overwriting it.
Context graphQlBearerContext(String accessToken) {
  if (accessToken.trim().isEmpty) throw const FormatException('An access token is required');
  return Context.fromList([HttpLinkHeaders(headers: {'Authorization': 'Bearer $accessToken'})]);
}

class GraphQlAuthLink extends Link {
  GraphQlAuthLink({required this.getToken, this.headerKey = 'Authorization'});

  final FutureOr<String?> Function() getToken;
  final String headerKey;

  @override
  Stream<Response> request(Request request, [NextLink? forward]) async* {
    final existing = request.context.entry<HttpLinkHeaders>()?.headers;
    if (existing != null && existing.keys.any((key) => key.toLowerCase() == headerKey.toLowerCase())) {
      yield* forward!(request);
      return;
    }
    final token = await getToken();
    if (token == null || token.isEmpty) {
      yield* forward!(request);
      return;
    }
    yield* forward!(request.updateContextEntry<HttpLinkHeaders>((headers) => HttpLinkHeaders(
      headers: <String, String>{...?headers?.headers, headerKey: token},
    )));
  }
}
