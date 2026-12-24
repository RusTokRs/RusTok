#!/usr/bin/env node
// Fast source-level guardrails for the rustok-auth admin FFA boundary.

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");
const failures = [];

function repoPath(relativePath) {
  return path.join(repoRoot, relativePath);
}

function readRepo(relativePath) {
  return readFileSync(repoPath(relativePath), "utf8");
}

function assertExists(relativePath) {
  if (!existsSync(repoPath(relativePath))) {
    failures.push(`${relativePath}: expected auth admin FFA file`);
  }
}

function assertNotExists(relativePath) {
  if (existsSync(repoPath(relativePath))) {
    failures.push(`${relativePath}: superseded auth execution path must be deleted`);
  }
}

function assertContains(text, marker, description) {
  if (!text.includes(marker)) failures.push(description);
}

function assertNotContains(text, marker, description) {
  if (text.includes(marker)) failures.push(description);
}

// Follow the production Rust owner, not a test fixture or a similar call
// elsewhere in the same file. These source checks complement runtime tests.
function rustFunction(source, name) {
  const start = new RegExp(`^([ \t]*)(?:pub(?:\\([^)]*\\))?\\s+)?(?:async\\s+)?fn\\s+${name}\\b`, "m").exec(source);
  if (!start) return "";
  const tail = source.slice(start.index);
  const end = new RegExp(`^${start[1]}}(?:\\s*$)`, "m").exec(tail);
  return end ? tail.slice(0, end.index).replace(/^\s*\/\/.*$/gm, "") : "";
}

function assertOrder(source, markers, description) {
  let end = 0;
  for (const marker of markers) {
    const remaining = source.slice(end);
    const match = typeof marker === "string"
      ? { index: remaining.indexOf(marker), length: marker.length }
      : (() => {
        const found = marker.exec(remaining);
        return found && { index: found.index, length: found[0].length };
      })();
    if (!match || match.index === -1) {
      failures.push(`${description}: missing or out-of-order ${marker}`);
      return;
    }
    end += match.index + match.length;
  }
}

function assertPattern(text, regex, description) {
  if (!regex.test(text)) failures.push(description);
}

const corePath = "crates/modules/rustok-auth/admin/src/core.rs";
const mutationPortPath = "crates/modules/rustok-auth/src/admin_mutations.rs";
const restContractPath = "crates/modules/rustok-auth/src/rest.rs";
const authConfigPath = "crates/modules/rustok-auth/src/config.rs";
const keyringPath = "crates/modules/rustok-auth/src/jwt_keyring.rs";
const recoveryPath = "apps/server/src/services/auth_lifecycle/recovery.rs";
const sessionsPath = "apps/server/src/services/auth_lifecycle/sessions.rs";
const oauthTenantIntegrityMigrationPath =
  "crates/modules/rustok-auth/src/migrations/m20260720_000002_enforce_oauth_tenant_integrity.rs";
const oauthConsentModelPath = "apps/server/src/models/oauth_consents.rs";
const oauthAppServicePath = "apps/server/src/services/oauth_app.rs";
const oauthTokenServicePath = "apps/server/src/services/oauth_token_service.rs";
const legacyOauthTokenMiddlewarePath =
  "apps/server/src/middleware/oauth_token_guard.rs";
const serverAuthControllerPath = "apps/server/src/controllers/auth.rs";
const serverOauthControllerPath = "apps/server/src/controllers/oauth.rs";
const serverUsersControllerPath = "apps/server/src/controllers/users.rs";
const authProviderPath = "apps/server/src/services/auth_admin_mutation_provider.rs";
const userAdminProviderPath =
  "apps/server/src/services/auth_admin_mutation_provider/user_admin.rs";
const lifecycleProviderPath = "apps/server/src/services/auth_lifecycle_provider.rs";
const authLifecycleServicePath = "apps/server/src/services/auth_lifecycle.rs";
const boundPasswordResetPath = "apps/server/src/services/auth_password_reset.rs";
const runtimeExtensionsPath = "apps/server/src/services/module_event_dispatcher.rs";
const authGraphqlPath = "crates/modules/rustok-auth/src/graphql/auth_mutation.rs";
const oauthGraphqlPath = "crates/modules/rustok-auth/src/graphql/mutation.rs";
const authGraphqlModPath = "crates/modules/rustok-auth/src/graphql/mod.rs";
const userGraphqlPath = "apps/server/src/graphql/mutations.rs";
const transportPath = "crates/modules/rustok-auth/admin/src/transport/mod.rs";
const nativeTransportPath = "crates/modules/rustok-auth/admin/src/transport/native_server_adapter.rs";
const uiPath = "crates/modules/rustok-auth/admin/src/ui/users.rs";
const detailUiPath = "crates/modules/rustok-auth/admin/src/ui/user_details.rs";
const oauthUiPath = "crates/modules/rustok-auth/admin/src/ui/oauth_apps.rs";
const loginUiPath = "crates/modules/rustok-auth/admin/src/ui/login.rs";
const registerUiPath = "crates/modules/rustok-auth/admin/src/ui/register.rs";
const resetUiPath = "crates/modules/rustok-auth/admin/src/ui/reset.rs";
const acceptInviteUiPath = "crates/modules/rustok-auth/admin/src/ui/accept_invite.rs";
const nextAcceptInvitePagePath = "apps/next-admin/src/app/accept-invite/page.tsx";
const profileUiPath = "crates/modules/rustok-auth/admin/src/ui/profile.rs";
const securityUiPath = "crates/modules/rustok-auth/admin/src/ui/security.rs";
const authAdminUiPath = "crates/modules/rustok-auth/admin/src/ui/auth_admin.rs";
const modelPath = "crates/modules/rustok-auth/admin/src/model.rs";
const i18nPath = "crates/modules/rustok-auth/admin/src/i18n.rs";
const planPath = "crates/modules/rustok-auth/docs/implementation-plan.md";
const registryPath = "docs/modules/registry.md";
const packagePath = "package.json";

for (const filePath of [corePath, mutationPortPath, restContractPath, authConfigPath, keyringPath, recoveryPath, sessionsPath, oauthTenantIntegrityMigrationPath, oauthConsentModelPath, oauthAppServicePath, oauthTokenServicePath, serverAuthControllerPath, serverOauthControllerPath, serverUsersControllerPath, authProviderPath, userAdminProviderPath, lifecycleProviderPath, authLifecycleServicePath, boundPasswordResetPath, runtimeExtensionsPath, authGraphqlPath, oauthGraphqlPath, authGraphqlModPath, userGraphqlPath, transportPath, nativeTransportPath, uiPath, detailUiPath, oauthUiPath, loginUiPath, registerUiPath, resetUiPath, acceptInviteUiPath, nextAcceptInvitePagePath, profileUiPath, securityUiPath, authAdminUiPath, modelPath, i18nPath, planPath, registryPath, packagePath]) {
  assertExists(filePath);
}
assertNotExists(legacyOauthTokenMiddlewarePath);

const core = readRepo(corePath);
const mutationPort = readRepo(mutationPortPath);
const restContract = readRepo(restContractPath);
const authConfig = readRepo(authConfigPath);
const oauthTenantIntegrityMigration = readRepo(oauthTenantIntegrityMigrationPath);
const oauthConsentModel = readRepo(oauthConsentModelPath);
const oauthAppService = readRepo(oauthAppServicePath);
const oauthTokenService = readRepo(oauthTokenServicePath);
const serverAuthController = readRepo(serverAuthControllerPath);
const serverOauthController = readRepo(serverOauthControllerPath);
const serverUsersController = readRepo(serverUsersControllerPath);
const authProvider = readRepo(authProviderPath);
const userAdminProvider = readRepo(userAdminProviderPath);
// The provider facade owns OAuth administration; user lifecycle mutations live
// in its Rust submodule so transaction-scoped helpers stay cohesive. Inspect
// the complete provider implementation rather than treating file layout as a
// behavioral boundary.
const authMutationProvider = `${authProvider}\n${userAdminProvider}`;
const lifecycleProvider = readRepo(lifecycleProviderPath);
const authLifecycleService = readRepo(authLifecycleServicePath);
const boundPasswordReset = readRepo(boundPasswordResetPath);
const runtimeExtensions = readRepo(runtimeExtensionsPath);
const authGraphql = readRepo(authGraphqlPath);
const oauthGraphql = readRepo(oauthGraphqlPath);
const authGraphqlMod = readRepo(authGraphqlModPath);
const userGraphql = readRepo(userGraphqlPath);
const transport = readRepo(transportPath);
const nativeTransport = readRepo(nativeTransportPath);
const ui = readRepo(uiPath);
const detailUi = readRepo(detailUiPath);
const oauthUi = readRepo(oauthUiPath);
const loginUi = readRepo(loginUiPath);
const registerUi = readRepo(registerUiPath);
const resetUi = readRepo(resetUiPath);
const acceptInviteUi = readRepo(acceptInviteUiPath);
assertNotContains(acceptInviteUi, ".sign_in(", `${acceptInviteUiPath}: accepting an invitation must not sign in`);
assertContains(acceptInviteUi, "clear_finished_confirmation_link(", `${acceptInviteUiPath}: retire the matching URL after a terminal outcome`);
assertContains(readRepo(nextAcceptInvitePagePath), "<AcceptInviteView", `${nextAcceptInvitePagePath}: mount the Auth-owned public invite view`);
const profileUi = readRepo(profileUiPath);
const securityUi = readRepo(securityUiPath);
const authAdminUi = readRepo(authAdminUiPath);
const model = readRepo(modelPath);
const i18n = readRepo(i18nPath);
const plan = readRepo(planPath);
const registry = readRepo(registryPath);
const packageJson = readRepo(packagePath);

assertPattern(
  rustFunction(serverOauthController, "token_handler"),
  /OAuthTokenService::exchange\s*\(\s*&ctx\s*,\s*tenant_ctx\.id\s*,\s*&req\s*,\s*retry_key\.as_ref\(\)\s*,?\s*\)/,
  `${serverOauthControllerPath}: token endpoint must call the hardened transactional service directly`,
);
for (const marker of [
  "handle_client_credentials",
  "handle_authorization_code",
  "handle_refresh_token",
]) {
  assertNotContains(
    serverOauthController,
    marker,
    `${serverOauthControllerPath}: superseded OAuth token handler remains: ${marker}`,
  );
}
for (const marker of [
  "commit_authorization_code_exchange",
  "commit_refresh_rotation",
  "OAuthTokens::update_many()",
  "rows_affected != 1",
  "refresh_rotation_consumes_a_token_exactly_once",
]) {
  assertContains(
    oauthTokenService,
    marker,
    `${oauthTokenServicePath}: missing one-shot OAuth transaction marker ${marker}`,
  );
}
assertPattern(
  rustFunction(oauthTokenService, "commit_authorization_code_exchange"),
  /consume_authorization_code\s*\(\s*&tx\s*,\s*code\s*,\s*now\s*,?\s*\)/,
  `${oauthTokenServicePath}: authorization code must be consumed in the exchange transaction`,
);
for (const marker of [
  "issue_client_credentials_token",
  "exchange_authorization_code",
  "issue_authorization_token_pair",
  "refresh_access_token",
]) {
  assertNotContains(
    oauthAppService,
    marker,
    `${oauthAppServicePath}: superseded OAuth token service remains: ${marker}`,
  );
}

const keyring = readRepo(keyringPath);
assertOrder(
  rustFunction(authConfig, "validate_jwt_key_pair"),
  ["algorithm.jose()", "Header::new(algorithm)", "Validation::new(algorithm)",
    "decode::<JwtKeyPairProbe>("],
  `${authConfigPath}: key-pair probe must sign and verify with the exact configured algorithm`,
);
assertOrder(
  rustFunction(keyring, "rsa_signing_key"),
  ["EncodingKey::from_rsa_pem", "verification_key(public_pem)", "rsa_public_components(",
    "rsa_pub_components_from_private_key", "from_private != public"],
  `${keyringPath}: signing key must match the selected public key`,
);
assertOrder(
  rustFunction(keyring, "verification_key"),
  ["DecodingKey::from_rsa_pem", "rsa_public_components("],
  `${keyringPath}: verification key must parse and validate RSA public components`,
);

assertOrder(
  rustFunction(keyring, "es256_verification_key"),
  ["DecodingKey::from_ec_pem", "point.len() != 65", "ECDSA_P256_SHA256_FIXED", ".parse()"],
  `${keyringPath}: verification-only EC keys must be validated on the P-256 curve`,
);

for (const marker of [
  "fk_oauth_tokens_tenant_app",
  "fk_oauth_tokens_tenant_user",
  "fk_oauth_codes_tenant_app",
  "fk_oauth_codes_tenant_user",
  "fk_oauth_consents_tenant_app",
  "fk_oauth_consents_tenant_user",
  "trg_auth_invite_consumptions_tenant",
  "trg_auth_oauth_apps_tenant_update",
  "trg_auth_users_oauth_tenant_update",
  "OAuth tenant-integrity migration found cross-tenant relations",
]) {
  assertContains(
    oauthTenantIntegrityMigration,
    marker,
    `${oauthTenantIntegrityMigrationPath}: missing fail-closed tenant-integrity marker ${marker}`,
  );
}
assertNotContains(
  authLifecycleService,
  "confirm_password_reset_runtime",
  `${authLifecycleServicePath}: unbound password-reset execution path must not return`,
);
assertOrder(
  rustFunction(boundPasswordReset, "confirm_bound_password_reset_runtime"),
  [
    "password_reset_credential_matches(",
    "lock_user_for_recovery(",
    "current.password_hash != user.password_hash",
    "update_password_if_active(&tx, &current, &new_hash, now)",
    /revoke_user_sessions_db_with_connection\s*\(\s*&tx\s*,/,
    /revoke_user_delegated_tokens_in_tx\s*\(\s*&tx\s*,/,
    "verify_recovery_credential_retirement(",
    "commit_auth_transaction(",
  ],
  `${boundPasswordResetPath}: reset must bind the credential and revoke sessions before commit`,
);
assertOrder(
  rustFunction(boundPasswordReset, "update_password_if_active"),
  ["users::Column::PasswordHash.eq(&observed_user.password_hash)",
    "users::Column::RecoveryRevision.eq(observed_user.recovery_revision)", ".exec(db)", "rows_affected == 1"],
  `${boundPasswordResetPath}: password update must compare the exact observed credential and affect one row`,
);
assertOrder(
  rustFunction(readRepo(sessionsPath), "revoke_user_sessions_db_with_connection"),
  ["lock_user_sessions_for_bulk_revocation(", "sessions::Entity::update_many()", ".exec(db)", "receipt.verify(db)"],
  `${sessionsPath}: reset must use verified, transaction-scoped direct-session revocation`,
);
assertContains(
  rustFunction(readRepo(recoveryPath), "commit_auth_transaction"), "tx.commit()",
  `${recoveryPath}: credential updates must commit the owning transaction`,
);
for (const marker of [
  "tenant_id: Uuid",
  "oauth_consents::Column::TenantId.eq(tenant_id)",
]) {
  assertContains(
    oauthConsentModel,
    marker,
    `${oauthConsentModelPath}: OAuth consent reads must retain tenant predicate ${marker}`,
  );
}

for (const marker of ["user_list_page", "user_list_query_params", "user_list_offset", "user_list_status", "user_list_page_size", "prepare_create_user_input", "prepare_update_user_input", "CreateUserInputError", "graphql_user_view", "GraphqlUserViewModel", "UserEditFormValues", "oauth_app_type_defaults", "prepare_create_oauth_app_input", "prepare_update_oauth_app_input", "format_oauth_app_timestamp", "oauth_app_list_item_view", "OAuthAppListItemViewModel", "prepare_login_request", "prepare_register_request", "prepare_password_reset_request", "prepare_change_password_request", "ChangePasswordInputError", "prepare_profile_name", "classify_auth_transport_error", "AuthTransportErrorKind"]) {
  assertContains(core, marker, `${corePath}: missing core-owned helper ${marker}`);
}
for (const marker of ["leptos::", "#[component]", "spawn_local", "GraphqlRequest"]) {
  assertNotContains(core, marker, `${corePath}: core must stay framework and transport free (${marker})`);
}
for (const marker of ["pub trait UserAdminMutationPort", "pub struct UserAdminMutationRuntime", "pub trait OAuthAdminPort", "pub struct OAuthAdminRuntime", "pub struct AuthAdminMutationContext", "async fn create_user", "async fn update_user", "async fn delete_user", "async fn create_oauth_app", "async fn update_oauth_app", "async fn rotate_oauth_app_secret", "async fn revoke_oauth_app"]) {
  assertContains(mutationPort, marker, `${mutationPortPath}: missing auth-owned mutation boundary marker ${marker}`);
}
for (const marker of [
  "pub struct LoginParams",
  "pub struct RefreshRequest",
  "pub struct RegisterParams",
  "pub struct AcceptInviteParams",
  "pub struct InviteAcceptResponse",
  "pub struct RequestResetParams",
  "pub struct ConfirmResetParams",
  "pub struct RequestVerificationParams",
  "pub struct ConfirmVerificationParams",
  "pub struct ChangePasswordParams",
  "pub struct UpdateProfileParams",
  "pub struct ResetRequestResponse",
  "pub struct VerificationRequestResponse",
  "pub struct GenericStatusResponse",
  "pub struct SessionItem",
  "pub struct SessionsResponse",
  "pub struct SessionListParams",
  "pub struct UserResponse",
  "pub struct UserInfo",
  "pub struct AuthResponse",
  "pub struct CookieSessionResponse",
  "pub struct LogoutResponse",
]) {
  assertContains(restContract, marker, `${restContractPath}: missing auth-owned REST DTO marker ${marker}`);
  assertNotContains(serverAuthController, marker, `${serverAuthControllerPath}: auth REST DTO ownership must stay in rustok-auth (${marker})`);
}
assertContains(restContract, "utoipa::ToSchema", `${restContractPath}: auth owner REST DTOs must preserve OpenAPI schema derives`);
assertContains(serverAuthController, "pub use rustok_auth::{", `${serverAuthControllerPath}: server controller should re-export owner REST DTOs for Swagger compatibility`);
assertContains(serverAuthController, "user_response_from_model", `${serverAuthControllerPath}: server controller may map persisted users into owner REST DTOs`);
assertNotContains(serverAuthController, "utoipa::ToSchema", `${serverAuthControllerPath}: server controller must not own auth OpenAPI DTO derives`);
assertNotContains(serverAuthController, "UserResponse::from_user_and_role", `${serverAuthControllerPath}: server controller must not rely on a host-owned UserResponse constructor`);
for (const marker of [
  "pub struct TokenRequest",
  "pub struct AuthorizeRequest",
  "pub struct BrowserAuthorizeRequest",
  "pub struct ConsentRequest",
  "pub struct BrowserSessionResponse",
  "pub struct TokenResponse",
  "pub struct TokenErrorResponse",
  "pub struct RevokeRequest",
]) {
  assertContains(restContract, marker, `${restContractPath}: missing auth-owned OAuth REST DTO marker ${marker}`);
  assertNotContains(serverOauthController, marker, `${serverOauthControllerPath}: OAuth REST DTO ownership must stay in rustok-auth (${marker})`);
}
assertContains(serverOauthController, "use rustok_auth::{", `${serverOauthControllerPath}: OAuth HTTP adapter must import owner REST DTOs`);
assertContains(serverOauthController, "fn oauth_error_response(error: TokenErrorResponse)", `${serverOauthControllerPath}: server may keep HTTP status mapping for owner OAuth error DTO`);
assertNotContains(serverOauthController, "impl axum::response::IntoResponse for TokenErrorResponse", `${serverOauthControllerPath}: server must not implement external HTTP traits for owner OAuth DTOs`);
assertNotContains(serverOauthController, "use serde::{Deserialize, Serialize}", `${serverOauthControllerPath}: OAuth controller must not own serde DTO definitions`);
for (const marker of [
  "pub struct UserItem",
  "pub struct UsersResponse",
  "pub struct UsersListParams",
]) {
  assertContains(restContract, marker, `${restContractPath}: missing auth-owned users REST DTO marker ${marker}`);
  assertNotContains(serverUsersController, marker, `${serverUsersControllerPath}: users REST DTO ownership must stay in rustok-auth (${marker})`);
}
assertContains(serverUsersController, "use rustok_auth::{UserItem, UsersListParams, UsersResponse};", `${serverUsersControllerPath}: users HTTP adapter must import owner REST DTOs`);
assertNotContains(serverUsersController, "use serde::{Deserialize, Serialize}", `${serverUsersControllerPath}: users controller must not own serde DTO definitions`);
assertNotContains(serverUsersController, "use utoipa::ToSchema", `${serverUsersControllerPath}: users controller must not own OpenAPI DTO derives`);
for (const marker of ["impl OAuthAdminPort for ServerAuthAdminMutationProvider", "impl UserAdminMutationPort for ServerAuthAdminMutationProvider", "AuthLifecycleService::create_user_in_tx", "has_any_effective_permission"]) {
  assertContains(authMutationProvider, marker, `${authProviderPath}: missing shared server auth mutation provider marker ${marker}`);
}
for (const [fn, write] of [
  ["create_oauth_app", "OAuthAppService::create_prepared_app_in_transaction("],
  ["update_oauth_app", "OAuthAppService::update_locked_app("],
  ["commit_prepared_oauth_secret_rotation", "OAuthAppService::rotate_locked_secret("],
  ["revoke_oauth_app", "OAuthAppService::revoke_locked_app("],
]) {
  assertOrder(
    rustFunction(authProvider, fn),
    ["lock_oauth_admin_authority(", write, "ensure_admin_settlement(", "tx.commit()"],
    `${authProviderPath}: ${fn} must write under live authority and verify settlement`,
  );
}
assertOrder(
  rustFunction(authProvider, "rotate_oauth_app_secret"),
  ["OAuthAppService::prepare_secret(", "commit_prepared_oauth_secret_rotation("],
  `${authProviderPath}: secret rotation must use the locked transaction`,
);
for (const marker of ["impl AuthLifecyclePort for ServerAuthLifecycleProvider", "AuthLifecycleService::login", "AuthLifecycleService::register", "AuthLifecycleService::refresh", "AuthLifecycleService::list_sessions"]) {
  assertContains(lifecycleProvider, marker, `${lifecycleProviderPath}: missing auth lifecycle provider marker ${marker}`);
}
for (const [fn, call] of [
  ["forgot_password", "AuthLifecycleService::request_password_reset_runtime("],
  ["reset_password", "AuthLifecycleService::confirm_bound_password_reset_runtime("],
]) {
  assertContains(
    rustFunction(lifecycleProvider, fn), call,
    `${lifecycleProviderPath}: ${fn} must delegate to the credential owner`,
  );
}
const createUser = rustFunction(userAdminProvider, "create_user");
assertPattern(
  createUser, /rustok_auth::user_flex::persist_in_tx\s*\(\s*&tx\s*,/,
  `${userAdminProviderPath}: localized values must share the create-user transaction`,
);
assertOrder(
  createUser,
  ["prepare_admin_transaction(", ".update(&tx)", "rustok_auth::user_flex::persist_in_tx(", "verify_creation_settlement(",
    'commit_auth_transaction(tx, "create_user")'],
  `${userAdminProviderPath}: user and localized values must be settled together before commit`,
);
assertContains(
  rustFunction(userAdminProvider, "update_user"), "rustok_auth::user_flex::prepare_update_in_tx(",
  `${userAdminProviderPath}: user update must use the owner custom-field preparation`,
);
assertOrder(
  createUser,
  ["prepare_admin_transaction(", "lock_user_admin_authority(", "admitted_user_flex_schema(", "rustok_auth::user_flex::prepare_create("],
  `${userAdminProviderPath}: User schema preparation must follow locked admission`,
);
const updateUser = rustFunction(userAdminProvider, "update_user");
assertOrder(
  updateUser,
  ["lock_user_admin_authority(", "if custom_fields_updated", "admitted_user_flex_schema(", "rustok_auth::user_flex::prepare_update_in_tx(", "rustok_auth::user_flex::persist_in_tx(", 'commit_auth_transaction(tx, "update_user")'],
  `${userAdminProviderPath}: exact selected User fields must share owner transaction and only follow explicit patch`,
);
for (const marker of ["fn parse_user_role", "value.trim().to_ascii_lowercase()", ".map(parse_user_role)", "parses_admin_user_enums_case_insensitively"]) {
  assertContains(authMutationProvider, marker, `${userAdminProviderPath}: shared provider must normalize admin user role/status enums from native and GraphQL adapters (${marker})`);
}
assertNotContains(authMutationProvider, "UserRole::from_str)\n            .transpose()\n            .map_err(map_custom_field_error)", `${userAdminProviderPath}: user role parse errors must map to validation errors, not custom-field errors`);
for (const marker of ["build_shared_runtime_extensions_with_host_providers", "AuthLifecycleRuntime::new", "OAuthAdminRuntime::new", "UserAdminMutationRuntime::new", "ServerAuthAdminMutationProvider::attached", "ServerAuthLifecycleProvider::attached"]) {
  assertContains(runtimeExtensions, marker, `${runtimeExtensionsPath}: missing auth provider registration marker ${marker}`);
}
for (const marker of ["AuthLifecycleRuntime", "AuthQuery", "AuthMutation", "OAuthAdminRuntime"]) {
  assertContains(authGraphqlMod, marker, `${authGraphqlModPath}: owner auth GraphQL must expose lifecycle runtime/root marker ${marker}`);
}
for (const marker of [".sign_in(", ".sign_up(", ".refresh_token(", ".forgot_password(", ".update_profile(", ".change_password(", ".reset_password(", ".logout(", ".revoke_session(", ".revoke_all_sessions(", ".accept_invite("]) {
  assertContains(authGraphql, marker, `${authGraphqlPath}: GraphQL auth mutations must consume shared lifecycle provider (${marker})`);
}
for (const marker of ["AuthLifecycleService::login", "AuthLifecycleService::register", "email_service_from_ctx", "crate::services", "crate::models", "sea_orm"]) {
  assertNotContains(authGraphql, marker, `${authGraphqlPath}: owner GraphQL must not bypass shared lifecycle provider (${marker})`);
}
for (const marker of [".create_oauth_app(", ".update_oauth_app(", ".rotate_oauth_app_secret(", ".revoke_oauth_app("]) {
  assertContains(oauthGraphql, marker, `${oauthGraphqlPath}: GraphQL OAuth mutations must consume shared provider (${marker})`);
}
for (const marker of ["OAuthAppService::create_app", "OAuthAppService::update_app", "OAuthAppService::rotate_secret", "OAuthAppService::revoke_app"]) {
  assertNotContains(oauthGraphql, marker, `${oauthGraphqlPath}: GraphQL adapter must not bypass shared OAuth mutation provider (${marker})`);
}
for (const marker of ["UserAdminMutationRuntime", ".create_user(", ".update_user(", ".delete_user("]) {
  assertContains(userGraphql, marker, `${userGraphqlPath}: GraphQL user mutations must consume shared provider (${marker})`);
}
for (const marker of ["AuthLifecycleService::create_user", "RbacService::replace_user_role", "FlexAttachedValuesService::delete_localized_values"]) {
  assertNotContains(userGraphql, marker, `${userGraphqlPath}: GraphQL user adapter must not bypass shared provider (${marker})`);
}
for (const marker of ["create_user_native", "update_user_native", "delete_user_native"]) {
  assertContains(nativeTransport, marker, `${nativeTransportPath}: missing native user mutation adapter marker ${marker}`);
  assertContains(transport, marker, `${transportPath}: user facade must be native-first (${marker})`);
}
assertContains(nativeTransport, "UserAdminMutationRuntime", `${nativeTransportPath}: native user mutations must consume the shared runtime`);
const tenantAdmission = rustFunction(nativeTransport, "extract_auth_admin_tenant");
assertOrder(
  tenantAdmission,
  ["leptos_axum::extract::<rustok_api::TenantContext>()", "require_auth_admin_tenant_scope("],
  `${nativeTransportPath}: native administration must bind the independently resolved tenant`,
);
// OAuth native requests must bind the observed session and tenant before
// resolving the owner runtime, including list reads.
assertOrder(
  rustFunction(nativeTransport, "oauth_mutation_context"),
  ["extract_auth_admin_tenant().await?", "expected_scope.matches_native(tenant.id, auth.session_id)", "bind_admin_credential("],
  "OAuth admin must bind the original tenant/session to the authenticated request",
);
for (const name of [
  "list_oauth_apps_native", "create_oauth_app_native", "update_oauth_app_native",
  "rotate_oauth_app_secret_native", "revoke_oauth_app_native",
]) {
  const section = rustFunction(nativeTransport, name);
  assertOrder(section, ["scope: UserAdminScope", "oauth_mutation_context(&scope).await?", ".port()"],
    `${name}: expected scope must be checked before the owner call`);
}
for (const name of ["user_mutation_context", "oauth_mutation_context"]) {
  assertOrder(
    rustFunction(nativeTransport, name),
    ["extract_auth_admin_tenant().await?", "module_runtime_extensions()", "bind_admin_credential("],
    `${nativeTransportPath}: ${name} must verify the tenant before resolving authority`,
  );
}
for (const [file, contents, name] of [
  [userGraphqlPath, userGraphql, "user_mutation_context"],
  [authGraphqlModPath, authGraphqlMod, "mutation_context"],
]) {
  assertOrder(
    rustFunction(contents, name),
    ["require_auth_admin_tenant_match(", "AuthAdminCredentialResolverHandle", ".bind("],
    `${file}: ${name} must verify the tenant before binding credentials`,
  );
}
for (const marker of ["leptos_axum::extract::<rustok_api::RequestContext>()", "leptos_axum::extract::<rustok_api::TenantContext>()", "tenant_context.default_locale", "locale,"]) {
  assertContains(nativeTransport, marker, `${nativeTransportPath}: native user mutation context must consume host-resolved locale (${marker})`);
}
for (const marker of ["leptos::", "sea_orm::", "apps::server"] ) {
  assertNotContains(mutationPort, marker, `${mutationPortPath}: mutation port must remain host and framework independent (${marker})`);
}
if (/derive\([^)]*Debug[^)]*\)\]\s*pub struct CreateUserCommand/.test(mutationPort)) {
  failures.push(`${mutationPortPath}: password-bearing create command must not derive Debug`);
}
for (const marker of ["fetch_users", "create_user", "fetch_user", "update_user_details"]) {
  assertContains(transport, marker, `${transportPath}: missing transport facade marker ${marker}`);
}
assertNotContains(ui, "CreateUserInput {", `${uiPath}: create DTO construction must remain core-owned`);
assertNotContains(detailUi, "UpdateUserInput {", `${detailUiPath}: update DTO construction must remain core-owned`);
assertContains(ui, "prepare_create_user_input", `${uiPath}: users UI must consume core create helper`);
assertContains(detailUi, "prepare_update_user_input", `${detailUiPath}: detail UI must consume core update helper`);
assertContains(ui, "graphql_user_view", `${uiPath}: users UI must consume shared user view mapping`);
assertContains(detailUi, "graphql_user_view", `${detailUiPath}: detail UI must consume shared user view mapping`);
for (const [filePath, source] of [[uiPath, ui], [detailUiPath, detailUi]]) {
  for (const marker of ["user.name.clone().unwrap_or_default()", "user.status.eq_ignore_ascii_case", "format!(\"/users/{}\""]) {
    assertNotContains(source, marker, `${filePath}: user presentation policy must remain core-owned (${marker})`);
  }
}
assertNotContains(oauthUi, "CreateOAuthAppInput {", `${oauthUiPath}: OAuth create DTO construction must remain core-owned`);
assertNotContains(oauthUi, "UpdateOAuthAppInput {", `${oauthUiPath}: OAuth update DTO construction must remain core-owned`);
assertContains(oauthUi, "prepare_create_oauth_app_input", `${oauthUiPath}: OAuth UI must consume core create helper`);
assertContains(oauthUi, "prepare_update_oauth_app_input", `${oauthUiPath}: OAuth UI must consume core update helper`);
assertContains(oauthUi, "oauth_app_list_item_view", `${oauthUiPath}: OAuth UI must consume core list-item view mapping`);
for (const marker of ["app.scopes.join(\", \")", "app.grant_types.join(\", \")", "app.managed_by_manifest", "format_oauth_app_timestamp(app.last_used_at)"]) {
  assertNotContains(oauthUi, marker, `${oauthUiPath}: OAuth list presentation policy must remain core-owned (${marker})`);
}
for (const marker of ["pub struct CreateOAuthAppInput", "pub struct UpdateOAuthAppInput"]) {
  assertContains(model, marker, `${modelPath}: missing framework-neutral OAuth DTO ${marker}`);
  assertNotContains(transport, marker, `${transportPath}: OAuth DTO ownership must stay in model (${marker})`);
}
assertContains(transport, "pub use crate::model::{CreateOAuthAppInput, UpdateOAuthAppInput};", `${transportPath}: transport must preserve OAuth DTO compatibility re-exports`);
for (const marker of ["rustok-admin-locale", "LocalStorage::get", "get_stored_locale"]) {
  assertNotContains(transport, marker, `${transportPath}: auth transport must not read package-local locale storage (${marker})`);
}
for (const [filePath, source, helper] of [
  [loginUiPath, loginUi, "prepare_login_request"],
  [registerUiPath, registerUi, "prepare_register_request"],
  [resetUiPath, resetUi, "prepare_password_reset_request"],
  [profileUiPath, profileUi, "prepare_profile_name"],
]) {
  assertContains(source, helper, `${filePath}: UI must consume core helper ${helper}`);
  assertNotContains(source, ".trim()", `${filePath}: request normalization must remain core-owned`);
}
for (const [file, source, helpers] of [
  [resetUiPath, resetUi, ["prepare_password_reset_link", "prepare_password_confirmation"]],
  [acceptInviteUiPath, acceptInviteUi, ["prepare_password_confirmation", "confirmation_failure"]],
  [profileUiPath, profileUi, ["prepare_email_change_request", "prepare_email_change_confirmation"]],
]) {
  for (const helper of helpers) {
    assertContains(core, `fn ${helper}(`, `${corePath}: missing form boundary ${helper}`);
    assertContains(source, `${helper}(`, `${file}: form must use ${helper}`);
  }
}
assertContains(profileUi, "StoredValue::new(route_context.locale)", `${profileUiPath}: use the host effective locale for admin profile copy`);
assertContains(profileUi, "{language_toggle()}", `${profileUiPath}: admin interface language is owned by the host toggle`);
for (const marker of ["profile.avatarLabel", "profile.timezoneLabel", "profile.userLocaleLabel",
  "profile.notificationsStatus", "profile.auditAction", "Callback::new(move |_| {})"]) {
  assertNotContains(profileUi, marker, `${profileUiPath}: do not render settings or actions without their owner contract (${marker})`);
}
assertNotContains(profileUi, "String::from(\"ru\")", `${profileUiPath}: profile UI must not hardcode a package-local locale default`);
for (const marker of ["err_str.contains(\"Unauthorized\")", "err_str.contains(\"HTTP\")", "err_str.contains(\"Network\")"]) {
  assertNotContains(profileUi, marker, `${profileUiPath}: profile transport error policy must remain core-owned (${marker})`);
  assertNotContains(securityUi, marker, `${securityUiPath}: security transport error policy must remain core-owned (${marker})`);
}
assertContains(securityUi, "prepare_change_password_request", `${securityUiPath}: security UI must consume core change-password request helper`);
assertNotContains(securityUi, "current_password.get().is_empty()", `${securityUiPath}: password validation must remain core-owned`);

if (!i18n.includes("declare_module_i18n!")) {
  for (const marker of ["include_str!(\"../locales/en.ftl\")", "include_str!(\"../locales/ru.ftl\")", "MESSAGES.t_for_locale"]) {
    assertContains(i18n, marker, `${i18nPath}: missing host-locale catalog marker ${marker}`);
  }
}
assertContains(i18n, "auth_transport_error_message", `${i18nPath}: missing shared localized transport-error mapping`);
assertContains(i18n, "localized_auth_transport_error", `${i18nPath}: classified directory errors must use the shared locale mapper`);
for (const [filePath, source] of [[uiPath, ui], [detailUiPath, detailUi]]) {
  assertOrder(source, [
    /Some\(Err\(kind\)\)\s*=>\s*view!/,
    /localized_auth_transport_error\([^\n]*?,\s*kind\)/,
  ], `${filePath}: directory read errors must render the shared localized category`);
  assertNotContains(source, 'format!("{}: {}", t_local("users.loadError"',
    `${filePath}: do not append transport diagnostics to a directory error`);
}
for (const [filePath, source] of [[profileUiPath, profileUi], [securityUiPath, securityUi]]) {
  assertContains(source, "auth_transport_error_message", `${filePath}: UI must consume shared localized transport-error mapping`);
}
for (const [filePath, source] of [[uiPath, ui], [detailUiPath, detailUi], [profileUiPath, profileUi], [securityUiPath, securityUi]]) {
  assertNotContains(source, "format!(\"{:?}\", e)", `${filePath}: raw mutation errors must not be rendered directly`);
}
for (const [name, response] of [["fetch_users", "GraphqlUsersResponse"], ["fetch_user", "UserDetailsSnapshot"]]) {
  const operation = rustFunction(transport, name);
  assertOrder(operation, [
    `Result<${response}, AuthTransportErrorKind>`,
    /UiTransportPath::NativeServer/,
    /classify_auth_transport_error\(/,
    /UiTransportPath::Graphql/,
    /classify_auth_transport_error\(/,
  ], `${transportPath}: ${name} must project failures in both transport profiles before UI serialization`);
}
for (const name of ["list_users_native", "user_details_native"]) {
  const operation = rustFunction(nativeTransport, name);
  assertContains(operation, "user_read_unavailable()", `${nativeTransportPath}: ${name} must project native read failures`);
  assertNotContains(operation, "server_error(err.to_string())", `${nativeTransportPath}: ${name} must not serialize raw diagnostics`);
}
const nextUsersViewPath = "apps/next-admin/packages/auth/src/users/components/users-view.tsx";
const nextUsersView = readRepo(nextUsersViewPath);
assertPattern(nextUsersView, /result\.status\s*===\s*'error'[\s\S]*?t\('toast\.load\.error'\)/,
  `${nextUsersViewPath}: directory read failures must use localized feedback`);
assertNotContains(nextUsersView, "{result.message}", `${nextUsersViewPath}: do not render raw directory read diagnostics`);
for (const marker of ["authAdmin.title", "authAdmin.usersTitle", "authAdmin.oauthTitle", "authAdmin.profileTitle", "authAdmin.securityTitle"]) {
  assertContains(authAdminUi, marker, `${authAdminUiPath}: auth admin landing copy must use host-locale catalog (${marker})`);
}
for (const marker of ["Identity & Access Control Panel", "User Accounts", "OAuth Connections", "Profile Settings", "Security & Sessions"]) {
  if (new RegExp(`>\\s*"${marker.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}"\\s*<`).test(authAdminUi)) {
    failures.push(`${authAdminUiPath}: auth admin landing copy must not be hardcoded (${marker})`);
  }
}
assertContains(ui, "on_page_change=", `${uiPath}: owner pages must not be paginated again by the grid`);
assertContains(ui, "p.set_total(total)", `${uiPath}: the grid must use the owner count`);
assertContains(nativeTransport, "resolve_persisted_role_slugs_on", `${nativeTransportPath}: user role labels must come from the RBAC owner`);
assertNotContains(nativeTransport, "ORDER BY CASE r.slug", `${nativeTransportPath}: role precedence must not be duplicated in the transport`);
assertNotContains(nativeTransport, "CAST(COUNT(*) AS INTEGER)", `${nativeTransportPath}: directory count must retain the PostgreSQL bigint type`);
assertNotContains(ui, "filter_users(", `${uiPath}: owner pages must not be filtered again in the UI`);
for (const marker of ["page.get() <= 1", "page.get() * limit.get()", "(*value - 1).max(1)"]) {
  assertNotContains(ui, marker, `${uiPath}: pagination policy must remain core-owned (${marker})`);
}
assertContains(plan, "verify-auth-admin-boundary.mjs", `${planPath}: local plan must mention boundary guardrail`);
assertContains(registry, "verify-auth-admin-boundary.mjs", `${registryPath}: registry must mention boundary guardrail`);
assertContains(plan, "OAuthAdminPort", `${planPath}: local plan must document the auth-owned mutation boundary`);
assertContains(registry, "verify-auth-admin-boundary.mjs", `${registryPath}: registry must mention boundary guardrail`);
assertContains(plan, "FFA status: `phase_b_ready`", `${planPath}: local plan must record the closed Phase B boundary`);
assertContains(registry, "| `auth` | admin | `phase_b_ready`", `${registryPath}: registry must match the local auth FFA status`);
assertContains(packageJson, "verify:auth:admin-boundary", `${packagePath}: missing auth boundary script`);
assertContains(packageJson, "npm run verify:auth:admin-boundary", `${packagePath}: aggregate FFA verification must include auth boundary`);

if (failures.length > 0) {
  console.error("auth admin boundary verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("auth admin boundary verification passed");
