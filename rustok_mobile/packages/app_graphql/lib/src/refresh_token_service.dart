import 'dart:math';

import 'package:graphql/client.dart';

import 'auth_session_store.dart';
import 'direct_access_projection.dart';

abstract class RefreshTokenService {
  /// Null means a confirmed rejection or an absent refresh credential.
  /// An unconfirmed attempt throws and must not clear the stored session.
  Future<AuthSession?> refresh(AuthSession session);
}

/// Diagnostics contain neither a credential nor a raw transport error.
class RefreshUnconfirmed implements Exception {
  const RefreshUnconfirmed([this.session]);

  /// Identity for explicit, conditional recovery; never included in diagnostics.
  final AuthSession? session;

  @override
  String toString() => 'Session refresh was not confirmed';
}

class GraphQlRefreshTokenService implements RefreshTokenService {
  GraphQlRefreshTokenService({required this.client});

  final GraphQLClient client;

  // A generation already submitted by this service must not start another
  // operation with a fresh proof after an ambiguous response.
  String? _lastAttemptToken;

  static const _attemptTimeout = Duration(seconds: 10);
  static final _refreshMutationDocument = gql(r'''
    mutation RefreshToken($refreshToken: String!) {
      refreshToken(input: { refreshToken: $refreshToken }) {
        accessToken
        refreshToken
        expiresIn
      }
    }
  ''');

  static String _newRetryKey() {
    final random = Random.secure();
    List<int> bytes;
    do {
      bytes = List.generate(32, (_) => random.nextInt(256));
    } while (bytes.every((byte) => byte == 0));
    return bytes.map((byte) => byte.toRadixString(16).padLeft(2, '0')).join();
  }

  @override
  Future<AuthSession?> refresh(AuthSession session) async {
    final refreshToken = session.refreshToken;
    if (refreshToken == null || refreshToken.trim().isEmpty) {
      return null;
    }
    if (_lastAttemptToken == refreshToken) {
      throw RefreshUnconfirmed(session);
    }
    final expected = directAccessProjection(session.accessToken);
    // Opaque credential-only callers remain supported; a malformed JWT-shaped
    // projection must not silently downgrade to an unbound refresh.
    if (expected == null && session.accessToken.contains('.')) {
      throw RefreshUnconfirmed(session);
    }

    final retryKey = _newRetryKey();
    _lastAttemptToken = refreshToken;
    final elapsed = Stopwatch()..start();
    for (var attempt = 0; attempt < 2; attempt++) {
      if (attempt != 0 && elapsed.elapsed >= const Duration(seconds: 20)) {
        break;
      }
      final startedAt = DateTime.now();
      final QueryResult result;
      try {
        result = await client.mutate(
          MutationOptions(
            document: _refreshMutationDocument,
            variables: <String, dynamic>{'refreshToken': refreshToken},
            context: Context.fromList([
              HttpLinkHeaders(headers: {
                'x-rustok-refresh-retry-key': retryKey,
                if (expected != null) rustokExpectedSessionIdHeader: expected.sessionId,
              }),
            ]),
            fetchPolicy: FetchPolicy.noCache,
            queryRequestTimeout: _attemptTimeout,
          ),
        ).timeout(_attemptTimeout);
      } catch (_) {
        // Delivery or response decoding can fail after commit. Never
        // propagate exceptions containing HTTP requests or token payloads.
        continue;
      }

      final exception = result.exception;
      if (exception != null) {
        final errors = exception.graphqlErrors;
        if (exception.linkException == null &&
            errors.isNotEmpty &&
            errors.every((error) =>
                error.extensions?['code'] == 'UNAUTHENTICATED')) {
          return null;
        }
        final ambiguous = exception.linkException != null ||
            errors.isEmpty ||
            errors.every((error) =>
                error.extensions?['code'] == 'INTERNAL_ERROR');
        if (ambiguous) {
          continue;
        }
        // Conflict, rate limiting, and other explicit rejections are not
        // automatic retries and do not establish that the lineage is dead.
        throw RefreshUnconfirmed(session);
      }

      final payload = result.data?['refreshToken'];
      if (payload is! Map<String, dynamic>) {
        continue;
      }
      final accessToken = payload['accessToken'];
      final successor = payload['refreshToken'];
      final expiresIn = payload['expiresIn'];
      if (accessToken is! String || accessToken.trim().isEmpty ||
          successor is! String || successor.trim().isEmpty ||
          successor == refreshToken || expiresIn is! int || expiresIn <= 0 ||
          expiresIn > 2592000) {
        continue;
      }
      // A different tenant, subject or session is an explicit inconsistency,
      // not an ambiguous transport failure. Never retry or publish it.
      if (expected != null && !expected.matches(directAccessProjection(accessToken))) {
        throw RefreshUnconfirmed(session);
      }
      // Use the earlier request-start sample so delivery latency cannot
      // extend the advertised lifetime. Do not retain an expired result.
      final expiresAt = startedAt.add(Duration(seconds: expiresIn));
      if (!DateTime.now().isBefore(expiresAt)) {
        continue;
      }
      return AuthSession(
        accessToken: accessToken,
        refreshToken: successor,
        expiresAt: expiresAt,
      );
    }
    throw RefreshUnconfirmed(session);
  }
}
