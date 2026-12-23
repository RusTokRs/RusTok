#!/usr/bin/env node

import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? path.resolve(configuredRoot)
  : path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (relativePath) => readFileSync(path.join(root, relativePath), "utf8");
const failures = [];
const requireText = (source, value, label) => {
  if (!source.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (source, value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};

const files = {
  kind: "crates/libs/rustok-api/src/context/principal_kind.rs",
  auth: "crates/libs/rustok-api/src/context/auth.rs",
  context: "crates/libs/rustok-api/src/context/mod.rs",
  api: "crates/libs/rustok-api/src/lib.rs",
  resolver: "apps/server/src/extractors/auth/mod.rs",
  resolverTests: "apps/server/src/extractors/auth/tests.rs",
  middleware: "apps/server/src/middleware/auth_context.rs",
  graphqlHost: "apps/server/src/controllers/graphql.rs",
  owner: "crates/modules/rustok-rbac/src/control_plane.rs",
  graphqlPolicy: "crates/modules/rustok-rbac/src/graphql/control_plane.rs",
  graphqlQuery: "crates/modules/rustok-rbac/src/graphql/query.rs",
  graphqlMutation: "crates/modules/rustok-rbac/src/graphql/mutation.rs",
  rest: "apps/server/src/controllers/artifact_permissions.rs",
  native: "crates/modules/rustok-rbac/admin/src/transport/native_server_adapter.rs",
  plan: "crates/modules/rustok-rbac/docs/implementation-plan.md",
  master: "docs/verification/PLATFORM_VERIFICATION_PLAN.md",
};

const sources = Object.fromEntries(
  Object.entries(files).map(([name, relativePath]) => [name, read(relativePath)]),
);

for (const marker of [
  "pub enum AuthPrincipalKind",
  "DirectUser",
  "DelegatedUser",
  "Service",
  "pub fn from_authenticated_facts",
  '"direct" if client_id.is_none() && !session_id.is_nil()',
  "authenticated_facts_classify_fail_closed",
  "Some(Self::DelegatedUser)",
  "Some(Self::Service)",
]) requireText(sources.kind, marker, `${files.kind}: host-neutral kind`);

for (const [grant, kind] of [
  ["authorization_code", "DelegatedUser"],
  ["client_credentials", "Service"],
]) {
  const pattern = new RegExp(
    `"${grant}"\\s+if client_id\\.is_some_and\\(\\|id\\| !id\\.is_nil\\(\\)\\) && session_id\\.is_nil\\(\\)\\s*=>\\s*\\{\\s*Some\\(Self::${kind}\\)`
  );
  if (!pattern.test(sources.kind))
    failures.push(`${files.kind}: ${grant} must require non-nil client and nil session`);
}

for (const marker of [
  "pub struct AuthPrincipalContext",
  "pub kind: AuthPrincipalKind",
  "pub struct AuthPrincipalContextExtension",
  "impl<S> FromRequestParts<S> for AuthPrincipalContext",
  "Authenticated principal kind is unavailable",
]) requireText(sources.auth, marker, `${files.auth}: typed request context`);

requireText(sources.context, "mod principal_kind;", `${files.context}: module`);
requireText(
  sources.context,
  "pub use principal_kind::AuthPrincipalKind;",
  `${files.context}: host-neutral export`,
);
requireText(
  sources.api,
  "AuthPrincipalKind, ChannelContext",
  `${files.api}: unconditional re-export`,
);

for (const marker of [
  "pub principal_kind: AuthPrincipalKind",
  "fn classify_access_token_claims(",
  "AuthPrincipalKind::from_authenticated_facts(",
  "let principal_kind = classify_access_token_claims(&claims)?;",
  "principal_kind,",
]) requireText(sources.resolver, marker, `${files.resolver}: single classification source`);

for (const marker of [
  "token_claim_classifier_returns_explicit_principal_kinds",
  "AuthPrincipalKind::DirectUser",
  "AuthPrincipalKind::DelegatedUser",
  "AuthPrincipalKind::Service",
  "principal_kind: AuthPrincipalKind::Service",
]) requireText(sources.resolverTests, marker, `${files.resolverTests}: resolver regression`);

for (const marker of [
  "AuthPrincipalContextExtension(",
  "AuthPrincipalContext::new(current_user.principal_kind)",
]) requireText(sources.middleware, marker, `${files.middleware}: HTTP/native propagation`);

// HTTP uses the typed principal from middleware admission. WebSocket
// initializes its own admitted connection context.
const httpGraphql = sources.graphqlHost.replace(/\s+/g, " ");
for (const marker of [
  "if let Some((mut auth, principal, scope)) = admission",
  "request = request .data(auth) .data(principal) .data(scope)",
  "ensure_http_graphql_scope_binding(&scope, &auth, principal.kind)",
]) requireText(httpGraphql, marker, `${files.graphqlHost}: HTTP GraphQL propagation`);

for (const marker of [
  "AuthPrincipalContext::new(current_user.principal_kind)",
  "data.insert(principal_context);",
]) requireText(sources.graphqlHost, marker, `${files.graphqlHost}: WebSocket GraphQL propagation`);

for (const [name, source] of [
  ["middleware", sources.middleware],
  ["graphqlHost", sources.graphqlHost],
]) {
  for (const forbidden of [
    "AuthPrincipalKind::from_authenticated_facts(",
    "fn graphql_principal_kind(",
    "auth.principal_kind_invalid",
    "graphql.auth_principal_kind_invalid",
    "graphql_ws.auth_principal_kind_invalid",
  ]) forbidText(source, forbidden, `${files[name]}: duplicate classification`);
}

for (const marker of [
  "pub struct RbacControlPlanePrincipal",
  "pub principal_kind: AuthPrincipalKind",
  "!principal.principal_kind.is_direct_user()",
  "principal.tenant_id != tenant_id",
  "delegated_and_service_principals_are_denied_even_with_management_permission",
]) requireText(sources.owner, marker, `${files.owner}: owner policy`);

for (const forbidden of [
  "principal.client_id",
  "principal.grant_type",
  "principal.session_id",
]) forbidText(sources.owner, forbidden, `${files.owner}: inferred authority`);

for (const [name, marker] of [
  ["graphqlPolicy", "principal_kind: principal_context.kind"],
  ["graphqlQuery", "data::<AuthPrincipalContext>()"],
  ["graphqlMutation", "data::<AuthPrincipalContext>()"],
  ["rest", "principal_context: AuthPrincipalContext"],
  ["native", "leptos_axum::extract::<AuthPrincipalContext>()"],
]) requireText(sources[name], marker, `${files[name]}: typed consumer`);

for (const [name, source] of [
  ["graphqlPolicy", sources.graphqlPolicy],
  ["rest", sources.rest],
  ["native", sources.native],
]) {
  // Native admin carries the admitted session ID in its mutation-scope
  // receipt; exclude only that exact identity fence from the inference guard.
  const checked = name === "native"
    ? source.replace(/mutation_scope:\s*\(!auth\.session_id\.is_nil\(\)\)\.then_some\(RbacMutationScope::Native\s*\{\s*tenant_id:\s*tenant\.id,\s*session_id:\s*auth\.session_id,\s*\}\)/, "")
    : source;
  for (const forbidden of [
    "session_id: auth.session_id",
    "client_id: auth.client_id",
    "grant_type: &auth.grant_type",
  ]) forbidText(checked, forbidden, `${files[name]}: transport inference`);
}

for (const marker of [
  "### P1. Explicit actor-kind contract",
  "[x] Add an explicit actor/principal kind",
  "[x] Preserve fail-closed compatibility",
  "[x] Add boundary tests proving",
  "Status: `in_progress`",
  "verify-rbac-explicit-principal-kind.mjs",
]) requireText(sources.plan, marker, `${files.plan}: implementation handoff`);

for (const marker of [
  "Current item: `core/rbac`",
  "Next item: `core/rbac`",
  "`core/rbac` — `crates/modules/rustok-rbac` — in_progress",
  "explicit typed principal kind",
]) requireText(sources.master, marker, `${files.master}: active cursor`);

if (failures.length > 0) {
  console.error("RBAC explicit principal-kind verification failed:");
  for (const failure of failures) console.error(`✗ ${failure}`);
  process.exit(Math.min(failures.length, 255));
}

console.log(
  "✔ authentication classifies one explicit principal kind and every RBAC control-plane transport consumes it without metadata fallback",
);
