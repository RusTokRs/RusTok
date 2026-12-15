import 'package:app_graphql/app_graphql.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:graphql/client.dart';

enum AuthFailureKind { unauthenticated, invalidInput, permissionDenied, conflict, rateLimited, unavailable }

// Matches the owner rate limiter maximum window.
const maxAuthRetryAfterSeconds = 365 * 24 * 60 * 60;

class AuthFailure implements Exception {
  const AuthFailure(this.kind, {this.retryAfter});
  final AuthFailureKind kind;
  final int? retryAfter;
  @override
  String toString() => 'Auth failure: ${kind.name}';
}

/// Only a consistent, explicit owner code is actionable. Transport failures,
/// mixed codes and unknown diagnostics remain unconfirmed.
AuthFailure? authFailure(Object? error) {
  if (error is AuthFailure) return error;
  if (error is! OperationException || error.linkException != null || error.graphqlErrors.isEmpty) return null;
  String? code;
  int? retryAfter;
  var conflictingRetry = false;
  for (final failure in error.graphqlErrors) {
    final current = failure.extensions?['code'];
    if (current is! String || (code != null && code != current)) return null;
    code = current;
    if (code == 'AUTH_RATE_LIMITED') {
      final value = failure.extensions?['retryAfter'];
      final parsed = value is int && value > 0 && value <= maxAuthRetryAfterSeconds ? value : null;
      if (retryAfter != null && parsed != null && retryAfter != parsed) conflictingRetry = true;
      retryAfter ??= parsed;
    }
  }
  final kind = switch (code) {
    'UNAUTHENTICATED' => AuthFailureKind.unauthenticated,
    'BAD_USER_INPUT' => AuthFailureKind.invalidInput,
    'PERMISSION_DENIED' => AuthFailureKind.permissionDenied,
    'CONFLICT' => AuthFailureKind.conflict,
    'AUTH_RATE_LIMITED' => AuthFailureKind.rateLimited,
    'NOT_FOUND' || 'INTERNAL_ERROR' || 'INTERNAL_SERVER_ERROR' || 'AUTH_RATE_LIMIT_BACKEND_UNAVAILABLE' => AuthFailureKind.unavailable,
    _ => null,
  };
  return kind == null ? null : AuthFailure(kind, retryAfter: conflictingRetry ? null : retryAfter);
}

abstract interface class AuthRepository {
  Future<AuthSession> signIn(String email, String password);
  Future<String?> currentEmail({String? accessToken});
  /// An explicit bearer fences logout to the coordinator's selected target.
  Future<void> signOut({String? accessToken});
}

final authRepositoryProvider = Provider<AuthRepository>((ref) => throw StateError(
  'The host must provide the Auth repository and session store.',
));

const mobileSignInMutation = r'''
mutation MobileSignIn($input: SignInInput!) {
  signIn(input: $input) { accessToken refreshToken expiresIn }
}''';

const mobileCurrentUserQuery = r'''query MobileCurrentUser { me { id email } }''';
const mobileLogoutMutation = r'''mutation MobileLogout { logout { success } }''';

class GraphQlAuthRepository implements AuthRepository {
  GraphQlAuthRepository(this.client, {GraphQLClient? publicClient}) : _publicClient = publicClient ?? client;
  final GraphQLClient client;
  final GraphQLClient _publicClient;

  @override
  Future<AuthSession> signIn(String email, String password) async {
    if (email.trim().isEmpty || password.isEmpty) {
      throw const FormatException('Email and password are required');
    }
    final started = DateTime.now();
    final result = await _publicClient.mutate(MutationOptions(document: gql(mobileSignInMutation),
      variables: {'input': {'email': email.trim(), 'password': password}}, fetchPolicy: FetchPolicy.noCache));
    if (result.hasException) throw authFailure(result.exception) ?? result.exception!;
    final payload = result.data?['signIn'];
    if (payload is! Map<String, dynamic>) throw const FormatException('Sign-in was not confirmed');
    final access = payload['accessToken'];
    final refresh = payload['refreshToken'];
    final expires = payload['expiresIn'];
    if (access is! String || access.isEmpty || refresh is! String || refresh.isEmpty ||
        expires is! int || expires <= 0 || expires > 2592000) {
      throw const FormatException('Sign-in was not confirmed');
    }
    final expiry = started.add(Duration(seconds: expires));
    if (!DateTime.now().isBefore(expiry)) throw const FormatException('Sign-in session already expired');
    return AuthSession(accessToken: access, refreshToken: refresh, expiresAt: expiry);
  }

  @override
  Future<String?> currentEmail({String? accessToken}) async {
    final result = await client.query(QueryOptions(document: gql(mobileCurrentUserQuery), fetchPolicy: FetchPolicy.networkOnly,
      context: accessToken == null ? const Context() : graphQlBearerContext(accessToken)));
    if (result.hasException) throw authFailure(result.exception) ?? result.exception!;
    final data = result.data?['me'];
    if (data is! Map<String, dynamic> || data['email'] is! String || (data['email'] as String).isEmpty) {
      throw const FormatException('Current user could not be confirmed');
    }
    return data['email'] as String;
  }

  @override
  Future<void> signOut({String? accessToken}) async {
    final result = await client.mutate(MutationOptions(document: gql(mobileLogoutMutation), fetchPolicy: FetchPolicy.noCache,
      context: accessToken == null ? const Context() : graphQlBearerContext(accessToken)));
    final exception = result.exception;
    if (exception != null) {
      if (authFailure(exception)?.kind == AuthFailureKind.unauthenticated) return;
      throw exception;
    }
    final data = result.data?['logout'];
    if (data is! Map<String, dynamic> || data['success'] != true) throw const FormatException('Sign-out was not confirmed');
  }
}
