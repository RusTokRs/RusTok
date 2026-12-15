"""Source-backed checks for shared mobile auth and host session rejection."""

from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


AUTH = "rustok_mobile/packages/rustok_auth_mobile/lib/src/"
STORE = "rustok_mobile/packages/app_graphql/lib/src/auth_session_store.dart"
ADMIN = "rustok_mobile/apps/rustok_admin_mobile/lib/app_shell/"
FRONT = "rustok_mobile/apps/rustok_frontend_mobile/lib/"
OWNER = "crates/modules/rustok-auth/src/graphql/"


def test_sign_in_classifies_only_explicit_owner_codes_and_retry_metadata():
    repository = read(AUTH + "repository.dart")
    errors = read("crates/libs/rustok-api/src/graphql/errors.rs")
    owner = read(OWNER + "mod.rs")
    rate = read(OWNER + "rate_limit.rs")
    limiter = read("apps/server/src/middleware/rate_limit_base.rs")
    assert 'error.linkException != null || error.graphqlErrors.isEmpty' in repository
    assert 'current is! String || (code != null && code != current)' in repository
    assert 'const maxAuthRetryAfterSeconds = 365 * 24 * 60 * 60;' in repository
    assert 'value is int && value > 0 && value <= maxAuthRetryAfterSeconds' in repository
    assert 'conflictingRetry ? null : retryAfter' in repository
    for code in ('UNAUTHENTICATED', 'BAD_USER_INPUT', 'PERMISSION_DENIED', 'CONFLICT', 'NOT_FOUND', 'INTERNAL_ERROR'):
        assert f"'{code}' => AuthFailureKind." in repository or f"'{code}' ||" in repository
        assert f'"{code}"' in errors
    assert "'INTERNAL_SERVER_ERROR'" in repository
    assert "'AUTH_RATE_LIMITED' => AuthFailureKind.rateLimited" in repository
    assert "'AUTH_RATE_LIMIT_BACKEND_UNAVAILABLE' => AuthFailureKind.unavailable" in repository
    for variant in ('InvalidCredentials', 'UserInactive', 'AccountLocked', 'EmailNotVerified'):
        assert f'AuthLifecycleMutationError::{variant} =>' in owner
        assert 'unauthenticated_auth_error' in owner
    assert 'AuthLifecycleMutationError::TenantUnavailable' in owner
    assert 'GraphQLError>::not_found("Not found")' in owner
    assert 'ext.set("code", "AUTH_RATE_LIMITED")' in rate
    assert 'ext.set("retryAfter", exceeded.retry_after as i64)' in rate
    assert 'ext.set("code", "AUTH_RATE_LIMIT_BACKEND_UNAVAILABLE")' in rate
    assert 'MAX_RATE_LIMIT_WINDOW: Duration = Duration::from_secs(365 * 24 * 60 * 60)' in limiter


def test_sign_in_retries_failed_publication_without_reissuing_credentials():
    screens = read(AUTH + "screens.dart")
    assert 'if (pending != null && !pending.isExpired)' in screens
    assert '_pendingSession = session;' in screens
    assert 'await widget.onSignedIn(session);' in screens
    assert 'Sign-in could not be saved on this device. Try again.' in screens
    assert 'Sign-in failed. Check your credentials and try again.' in screens
    assert 'Too many sign-in attempts. Try again in ${failure.retryAfter} seconds.' in screens
    assert 'Sign-in is temporarily unavailable. Try again.' in screens
    assert 'Sign-in could not be confirmed. Check your connection and try again.' in screens
    assert 'if (!mounted) return;' in screens
    assert 'onChanged: _credentialsChanged' in screens
    assert '_clearPending(); _error = null;' in screens
    assert '_email.text == _pendingEmail && _password.text == _pendingPassword' in screens


def test_hosts_use_public_sign_in_and_conditional_rejection_of_expired_sessions():
    repository = read(AUTH + "repository.dart")
    admin = read(ADMIN + "auth_bootstrap.dart")
    storefront = read(FRONT + "app_shell/storefront_context.dart")
    router = read(FRONT + "routes/storefront_router.dart")
    assert 'GraphQlAuthRepository(this.client, {GraphQLClient? publicClient})' in repository
    assert 'await _publicClient.mutate' in repository
    assert 'publicClient: ref.watch(refreshClientProvider)' in admin
    assert 'publicClient: ref.watch(storefrontRefreshClientProvider)' in storefront
    assert 'accessToken' not in admin.split('final refreshClientProvider', 1)[1].split('final refreshTokenServiceProvider', 1)[0]
    assert 'accessToken' not in storefront.split('final storefrontRefreshClientProvider', 1)[1].split('final storefrontSessionManagerProvider', 1)[0]
    assert 'authFailure(result.exception)' in admin
    assert 'authFailure(error)?.kind != AuthFailureKind.unauthenticated' in storefront
    assert 'clearIfCurrentSession(effective)' in admin
    assert 'clearIfCurrentSession(session)' in storefront
    assert 'if (ref.mounted && (cleared || (await store.read()) != null)) ref.invalidate(authSessionProvider)' in admin
    assert 'if (ref.mounted && (cleared || (await store.read()) != null)) ref.invalidate(storefrontSessionProvider)' in storefront
    assert 'email.asData != null && email.asData!.value == null' in router
    assert 'Account details are unavailable.' in router


def test_session_clear_is_atomic_and_compares_credentials_without_timezone_bias():
    store = read(STORE)
    secure = read(AUTH + "secure_session_store.dart")
    assert 'Future<bool> clearIfCurrentSession(AuthSession session);' in store
    assert 'expiresAt?.microsecondsSinceEpoch == other.expiresAt?.microsecondsSinceEpoch' in store
    assert 'if (_session == null || !_session!.hasSameCredentials(session)) return false;' in store
    assert 'Future<bool> clearIfCurrentSession(AuthSession session) => _serial(() async {' in secure
    assert 'if (state.session == null || !state.session!.hasSameCredentials(session)) return false;' in secure
    assert 'await _persist(_StoredState(revision: state.revision + 1));' in secure


def test_sign_out_keeps_remote_confirmation_and_preserves_replacement_sessions():
    coordinator = read(AUTH + "sign_out.dart")
    screens = read(AUTH + "screens.dart")
    admin = read(ADMIN + "app_shell_page.dart")
    router = read(FRONT + "routes/storefront_router.dart")
    owner = read("apps/server/src/services/auth_lifecycle/sessions.rs")
    assert 'if (!_remoteConfirmed)' in coordinator
    assert 'final AuthSession? current;' in coordinator
    assert 'if (current != null && !current.hasSameCredentials(target))' in coordinator
    assert 'await repository.signOut(accessToken: target?.accessToken);' in coordinator
    repository = read(AUTH + "repository.dart")
    assert 'Future<void> signOut({String? accessToken});' in repository
    logout = repository.split('Future<void> signOut({String? accessToken}) async {', 1)[1]
    assert 'context: accessToken == null ? const Context() : graphQlBearerContext(accessToken)' in logout
    assert '_remoteConfirmed = true;' in coordinator
    assert 'if (!await store.clearIfCurrentSession(target))' in coordinator
    assert 'return SignOutResult.superseded;' in coordinator
    assert 'throw const SignOutLocalFailure();' in coordinator
    assert 'Sign-out was confirmed, but this device could not clear the session. Retry.' in screens
    assert 'Too many sign-out attempts. Try again in $retry seconds.' in screens
    assert 'signOutCoordinatorProvider' in admin and 'signOutCoordinatorProvider' in router
    assert 'session: session' in admin and 'session: value' in router
    assert 'if (result == SignOutResult.completed)' in router
    assert 'if observed.revoked_at.is_some()' in owner
    assert 'return Ok(());' in owner


def test_unconfirmed_refresh_offers_explicit_reauthentication_without_silent_clear():
    screens = read(AUTH + "screens.dart")
    admin = read(ADMIN + "app_shell_page.dart")
    router = read(FRONT + "routes/storefront_router.dart")
    coordinator = read(AUTH + "sign_out.dart")
    manager = read("rustok_mobile/packages/app_graphql/lib/src/auth_session_manager.dart")
    assert 'case RefreshClaim.alreadyAttempted:' in manager
    assert 'throw RefreshUnconfirmed(current);' in manager
    assert 'if (error is RefreshUnconfirmed && (error.session == null || !error.session!.hasSameCredentials(current)))' in manager
    assert 'Session renewal could not be confirmed. Sign in again to continue.' in screens
    assert 'Session could not be cleared on this device. Retry.' in screens
    assert 'if (error is RefreshUnconfirmed)' in admin and 'final target = error.session;' in admin
    assert 'if (error is RefreshUnconfirmed)' in router and 'final target = error.session;' in router
    assert 'expected: target' in admin and 'expected: target' in router
    assert 'if (expected != null) return store.clearIfCurrentSession(expected);' in coordinator
    assert 'final current = await store.read();' in coordinator
    assert 'if (current == null) return false;' in coordinator
    assert 'return store.clearIfCurrentSession(current);' in coordinator


def test_direct_access_refresh_changes_the_bearer_even_in_the_same_second():
    owner = read("crates/modules/rustok-auth/src/jwt.rs")
    lifecycle = read("apps/server/src/services/auth_lifecycle/refresh.rs")
    manager = read("rustok_mobile/packages/app_graphql/lib/src/auth_session_manager.dart")
    assert 'direct_nonce: Some(Uuid::new_v4())' in owner
    assert 'direct_nonce: None' in owner
    assert 'claims.direct_nonce.is_some_and(|nonce| !nonce.is_nil())' in owner
    assert 'claims.direct_nonce.is_none()' in owner
    assert 'claims.jti.is_none()' in owner
    assert 'claims.jti.is_some_and(|id| !id.is_nil())' in owner
    assert 'direct_access_issuances_differ_even_with_identical_numeric_dates' in owner
    assert 'assert_eq!(first_claims.iat, second_claims.iat);' in owner
    assert 'assert_ne!(first_nonce, second_nonce);' in owner
    assert 'direct_nonce_is_required_and_oauth_cannot_supply_it' in owner
    assert 'deserialize_with = "deserialize_present_direct_nonce"' in owner
    assert 'Some(serde_json::Value::Null)' in owner
    assert 'Some(serde_json::json!(Uuid::nil()))' in owner
    assert 'rustok_auth::issue_direct_access_token(' in lifecycle
    assert 'refreshed.accessToken == current.accessToken' in manager
    assert 'throw RefreshUnconfirmed(current);' in manager


def test_mobile_refresh_binds_expected_lineage_and_rejects_replacement_identity():
    projection = read("rustok_mobile/packages/app_graphql/lib/src/direct_access_projection.dart")
    service = read("rustok_mobile/packages/app_graphql/lib/src/refresh_token_service.dart")
    manager = read("rustok_mobile/packages/app_graphql/lib/src/auth_session_manager.dart")
    owner = read("crates/modules/rustok-auth/src/graphql/mod.rs")
    crypto = read("crates/modules/rustok-auth/src/crypto.rs")
    cors = read("apps/server/src/middleware/cors.rs")
    assert "const rustokExpectedSessionIdHeader = 'x-rustok-expected-session-id';" in projection
    assert "payload['grant_type'] != 'direct'" in projection
    assert "payload['session_id']" in projection and "payload['sub']" in projection and "payload['tenant_id']" in projection
    assert 'sessionId == other.sessionId && userId == other.userId && tenantId == other.tenantId' in projection
    assert 'if (expected != null) rustokExpectedSessionIdHeader: expected.sessionId' in service
    assert "expected == null && session.accessToken.contains('.')" in service
    assert 'expected != null && !expected.matches(directAccessProjection(accessToken))' in service
    assert 'expected != null && !expected.matches(directAccessProjection(refreshed.accessToken))' in manager
    assert 'if ((await _store.readSnapshot()).revision != snapshot.revision)' in manager
    assert 'EXPECTED_SESSION_ID_HEADER' in owner and 'parse_expected_session_id' in owner
    assert 'pub const EXPECTED_SESSION_ID_HEADER: &str = "x-rustok-expected-session-id";' in crypto
    assert 'HeaderName::from_static(rustok_auth::EXPECTED_SESSION_ID_HEADER)' in cors


def test_queued_mobile_recovery_reobserves_current_session_before_reusing_an_operation():
    manager = read("rustok_mobile/packages/app_graphql/lib/src/auth_session_manager.dart")
    tests = read("rustok_mobile/packages/app_graphql/test/auth_session_manager_test.dart")
    sign_out = read("rustok_mobile/packages/rustok_auth_mobile/test/sign_out_test.dart")
    repository = read("rustok_mobile/packages/rustok_auth_mobile/test/repository_test.dart")
    assert 'if (identical(_inFlight, operation)) _inFlight = null;' in manager
    assert 'try { await active.future; } catch (error, stack)' in manager
    assert 'if (current.revision != original.revision)' in manager
    assert 'if (latest.revision != original.revision)' in manager
    assert 'final snapshot = await snapshotFuture;' in manager
    assert 'if (current.session == null || !current.session!.hasSameCredentials(rejected)) return current.session;' in manager
    assert 'failure is! AuthSessionSuperseded' in manager
    assert 'failure is! RefreshUnconfirmed || latest.refreshClaimed' in manager
    assert 'ordinary reads see a replacement login while an older refresh is pending' in tests
    assert 'a replacement login can refresh independently while an older operation is pending' in tests
    assert 'a queued ordinary read reobserves a replacement published during refresh' in tests
    assert 'a queued read does not return same credentials when a new revision is already claimed' in tests
    assert 'a 401 for a replacement cannot inherit an older pending refresh' in tests
    assert 'a 401 rechecks the store after an older ordinary read returned stale data' in tests
    assert 'a replacement published after an older confirmed clear can recover its own 401' in tests
    assert 'same-credential explicit replacement allows a queued 401 after supersession' in tests
    assert "expect(repository.bearers, ['old', 'new']);" in sign_out
    assert "expect(headers, ['Bearer target', 'Bearer replacement']);" in repository


def test_expiry_and_http_401_recovery_are_revisioned_and_do_not_replay_mutations():
    manager = read("rustok_mobile/packages/app_graphql/lib/src/auth_session_manager.dart")
    transport = read("rustok_mobile/packages/app_graphql/lib/src/auth_transport.dart")
    expiry = read("rustok_mobile/packages/app_graphql/lib/src/session_expiry.dart")
    factory = read("rustok_mobile/packages/app_graphql/lib/src/graphql_client_factory.dart")
    admin = read(ADMIN + "auth_bootstrap.dart")
    storefront = read(FRONT + "app_shell/storefront_context.dart")
    router = read(FRONT + "routes/storefront_router.dart")
    owner = read("apps/server/src/controllers/graphql.rs")
    assert 'recoverRejectedSession(AuthSession rejected)' in manager
    assert 'if (rejected != null && !current.hasSameCredentials(rejected)) return current;' in manager
    assert 'if (snapshot.refreshClaimed) throw RefreshUnconfirmed(current);' in manager
    assert 'refreshed.hasSameCredentials(current)' in manager
    assert 'refreshed.accessToken == current.accessToken' in manager
    assert 'error is ServerException && error.statusCode == 401' in transport
    assert 'error.parsedResponse?.errors?.isNotEmpty' in transport
    assert 'error.parsedResponse?.data == null' in transport
    assert 'error.graphqlErrors.isNotEmpty' in transport
    assert 'graphQlBearerContext(String accessToken)' in transport
    assert 'existing.keys.any((key) => key.toLowerCase() == headerKey.toLowerCase())' in transport
    assert 'GraphQlAuthLink(getToken:' in factory
    assert 'return remaining > Duration.zero ? remaining : null;' in expiry
    assert 'Timer(delay, onExpired)' in expiry
    assert 'const _maxTimerDelay = Duration(days: 7)' in expiry
    assert 'remaining.inMilliseconds + extra' in expiry
    assert 'scheduleAuthSessionExpiry(session' in admin and 'ref.onDispose(timer.cancel)' in admin
    assert 'scheduleAuthSessionExpiry(session' in storefront and 'ref.onDispose(timer.cancel)' in storefront
    assert 'if (ref.mounted)' in admin and 'if (ref.mounted)' in storefront
    assert 'isGraphQlHttpUnauthorized(result.exception)' in admin
    assert 'recoverRejectedSession(session)' in admin and 'accessToken: recovered.accessToken' in admin
    assert 'isGraphQlHttpUnauthorized(error)' in storefront
    assert 'recoverRejectedSession(session)' in storefront and 'accessToken: recovered.accessToken' in storefront
    assert 'email.error is RefreshUnconfirmed' in router
    assert 'Err(StatusCode::UNAUTHORIZED)' in owner
