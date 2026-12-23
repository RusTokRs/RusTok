import { readFileSync } from "node:fs";
const read = (file) => readFileSync(new URL("../../" + file, import.meta.url), "utf8");
function requireMarkers(file, markers) {
  const source = read(file);
  for (const marker of markers) {
    if (!source.includes(marker)) throw new Error(`${file}: missing ${marker}`);
  }
}
requireMarkers("crates/modules/rustok-auth/src/jwt.rs", [
  "MAX_AUTH_JWT_BYTES: usize = 16 * 1024",
  "token.len() > MAX_AUTH_JWT_BYTES",
  "oauth_scope_list_is_bounded(input.scopes)",
  "oauth_scope_list_is_bounded(&claims.scopes)",
  "fn jwt_wire_admission_bounds_all_segments_and_issuance"
]);
requireMarkers("crates/libs/rustok-api/src/context/oauth_scope.rs", [
  "MAX_OAUTH_SCOPE_COUNT", "MAX_OAUTH_SCOPE_TOKEN_BYTES",
  "MAX_OAUTH_SCOPE_BYTES", "oauth_scope_list_is_bounded",
  "wire_and_list_share_token_count_and_aggregate_limits"
]);
requireMarkers("crates/libs/rustok-api/src/context/auth.rs", [
  "if !oauth_scope_list_is_bounded(scopes)",
  "AuthPrincipalKind::from_authenticated_facts",
  "oauth_scope_list_is_bounded(&self.scopes)"
]);
for (const file of [
  "controllers/oauth.rs", "extractors/auth/mod.rs", "services/oauth_app.rs",
  "services/oauth_consent_service.rs", "services/oauth_token_service.rs"
]) requireMarkers("apps/server/src/" + file, ["oauth_scope_list_is_bounded"]);
requireMarkers("apps/server/src/services/worker_service_context.rs", ["rustok_auth::MAX_AUTH_JWT_BYTES"]);
requireMarkers("crates/modules/rustok-auth/src/graphql/rate_limit.rs", [
  'OperationType::Query, "sessions"', 'OperationType::Mutation, "createUser"',
  'OperationType::Mutation, "updateUser"', 'OperationType::Mutation, "issueUserInvite"',
  'OperationType::Mutation, "createOAuthApp"', 'OperationType::Mutation, "rotateOAuthAppSecret"'
]);
console.log("Auth credential wire, OAuth scope admission and GraphQL rate-limit contracts passed");
