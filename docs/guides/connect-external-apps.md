---
id: doc://docs/guides/connect-external-apps.md
kind: project_overview
language: markdown
last_verified_snapshot: snap_jsonl_00000021
source_language: markdown
status: verified
---
# How to Connect External Apps (OAuth2)

RusTok supports two OAuth app groups:

- `first_party` and `embedded` frontends are managed automatically from `modules.toml`.
- `third_party`, `mobile`, and `service` apps are managed manually through GraphQL, the admin UIs, or the CLI task.

## App Types

- `ThirdParty`: browser-based or partner integrations. Consent is required.
- `Mobile`: public native clients that use PKCE; client secrets are not used for their token or revocation requests. Never embed a client secret in a mobile binary.
- `Service`: machine-to-machine clients that use `client_credentials`.
- `FirstParty`: standalone Admin or Storefront frontends. These are manifest-managed and are not created manually.
- `Embedded`: frontends compiled into the server binary. These are manifest-managed and do not use OAuth login flows.

## 1. Manifest-Managed Frontends

Standalone frontends are registered from `modules.toml`. The manifest is the source of truth for:

- `build.admin.public_url`
- `build.admin.redirect_uris`
- `build.storefront[*].public_url`
- `build.storefront[*].redirect_uris`

Rules:

- `embedded` apps are created automatically when the surface is embedded into the server.
- standalone `first_party` admin/storefront apps are created automatically with `authorization_code` and `client_credentials`.
- Storefront IDs become OAuth app slugs. Use distinct IDs and avoid
  `leptos-storefront` and names ending in `-admin`, which are reserved even
  when those surfaces are disabled. If an admin slug was previously shared
  with a storefront, rename the storefront entry and rotate the admin secret
  before using the admin connection.
- manual edits and revocation are blocked for manifest-managed apps in both admin UIs.
- client secret rotation is allowed for standalone `first_party` apps. It
  revokes their service tokens but keeps public browser PKCE tokens.
- Reapplying an unchanged standalone connection preserves its timestamps and
  credentials and does not create another translation change.
- Removing a managed connection retires its secret along with tokens and
  consent. Re-adding it keeps the client ID for browser PKCE; provision a new
  secret before resuming confidential SSR requests.
- rotating a service or third-party client secret revokes that app's existing
  OAuth tokens. Reacquire them after installing the new secret.

App reconciliation runs:

- during server bootstrap after `modules.toml` validation
- after release activation, so the active runtime and OAuth registry stay aligned

## 2. Creating Manual Apps

You can manage manual OAuth apps from both admin UIs:

1. Open **App Connections**.
2. Click **Create New App**.
3. Choose `ThirdParty`, `Mobile`, or `Service`.
4. Fill in `redirectUris`, `scopes`, `grantTypes`, and `grantedPermissions` when the app uses `client_credentials`.
5. Save the displayed `clientSecret` immediately for confidential ThirdParty and Service clients. Mobile clients use public PKCE authentication: do not embed or rely on the displayed secret. Secret rotation is disabled for Mobile apps.

Changing redirect URIs, scopes, grant types, or granted permissions retires
the app's existing tokens, unused authorization codes, and consent. Changing
only display details does not. Revoking a manual app disables it and retires
the same access; repeating the revocation preserves the original revocation
time rather than recording a new one.

Both admin dialogs send one rotation at a time and reveal the new secret
only when the server confirms the selected app and returns its secret. If the
response is lost, the old secret may already be invalid. The new secret cannot
be looked up and the dialog does not retry. Check whether the integration can
still authenticate before starting another explicitly confirmed rotation.

The same operations are available via GraphQL:

- `createOAuthApp`
- `updateOAuthApp`
- `rotateOAuthAppSecret`
- `revokeOAuthApp`
- `oauthApps`
- `myAuthorizedApps`

## 3. Bootstrapping a Manual App via CLI

For local development you can create a test app with the built-in task:

```bash
cd apps/server
rustok-cli oauth create-app --name "My Postman Client" --slug postman-dev
```

This prints a one-time `client_secret`.

## 4. Browser Authorization Flow

The authorization query and consent form require UTF-8 with valid percent
encoding and a single value for each parameter. The JSON authorization
endpoint requires an object with unique top-level keys. Malformed or
duplicate values are rejected before looking up the application.

With an HTTPS issuer, discovery advertises
`authorization_response_iss_parameter_supported`. The browser callback includes
`iss` on success and denial. Compare its decoded value exactly with the
`issuer` from discovery before using the response, as specified by
[RFC 9207](https://www.rfc-editor.org/rfc/rfc9207.html). Keep `iss` out of registered
redirect URI query parameters. Local HTTP development issuers omit this feature.


Browser install/login flow uses `GET /api/oauth/authorize`.

Required query parameters:

- `response_type=code`
- `client_id`
- `redirect_uri`
- `code_challenge`
- `code_challenge_method=S256`
- optional `scope`
- optional `state`

Behaviour:

- `first_party` apps skip consent and redirect immediately with `code` and optional `state`
- `third_party` apps render a server-hosted consent page when consent is missing
- approving consent submits to `POST /api/oauth/consent`
- denying consent redirects back with `error=access_denied`

Current server-hosted consent pages expect an authenticated user access token. In practice this means:

- first-party frontends should call `POST /api/oauth/browser-session` with the current bearer token
- then open `GET /api/oauth/authorize` in the browser
- the temporary OAuth browser session cookie is cleared after the authorization redirect

## 5. Token Exchange

Use `POST /api/oauth/token` for machine/API steps:

- `authorization_code` + PKCE (`S256` only)
- `refresh_token`
- `client_credentials`

#### Safe refresh retries

A refresh request may commit on the server even when the response is lost. To recover
that exact operation, clients may send the optional
`x-rustok-refresh-retry-key` header on `refresh_token` requests:

1. Generate a fresh 32-byte value with a cryptographically secure random generator
   for each logical refresh operation; encode it as exactly 64 lowercase hex characters
   and reject the all-zero value.
2. Keep the original refresh bearer, client authentication, requested scope and key
   together while the request outcome is ambiguous.
3. Only after a timeout, connection reset or other ambiguous transport outcome, retry
   the exact same request with the same key within 30 seconds. Do not retry a definitive
   OAuth error as if it were an ambiguous commit.
4. On success, atomically persist the returned access/refresh token pair and discard
   the retry key. The recovered response contains a fresh access registration and the
   same refresh successor; it does not create another refresh row or extend its expiry.

A changed scope, wrong or duplicate key, revoked successor, or retry outside the
recovery window fails closed. Presenting the stale refresh bearer after the grace
window is treated as replay and can revoke its token family. Never log or echo the
key, put it in a URL, or send it to analytics; reverse proxies and telemetry must
redact it as well.

For `client_credentials`:

- OAuth `scopes` still gate transport/API intent.
- RusToK domain access is resolved separately from `oauth_apps.granted_permissions`.
- The server reads `granted_permissions` live on every service-token request, so app deactivation or permission edits apply immediately.

Both admin clients let you configure **Granted Permissions** separately from
**Scopes** and preload the stored permissions when editing a connection. For a
service app, enter at least one permission you are authorized to delegate.
Manual third-party clients must supply their own HTTPS callback URL.


Related endpoints:

- `POST /api/oauth/revoke`
- `GET /api/oauth/userinfo` and `POST /api/oauth/userinfo`: send the delegated
  access token in the `Authorization: Bearer` header. `openid` is required;
  `profile` and `email` control disclosure of the corresponding claims.
  Authentication and scope errors use a Bearer `WWW-Authenticate` challenge.
- `GET /.well-known/oauth-authorization-server`
- `GET /.well-known/openid-configuration`

Token exchange and revocation require a single `Content-Type` and reject
duplicate parameters and malformed form encoding. When using HTTP Basic,
omit both `client_id` and `client_secret` from the body, including JSON
properties set to `null`.

Revoking a service token requires confidential client authentication with the
current secret. For a first-party app that has both browser and SSR flows, a
secretless revocation is limited to the browser's delegated user tokens.

## 6. Operational Rules

- `authorization_code` apps must have at least one `redirect_uri`.
- `service` apps cannot use `authorization_code`.
- Apps using `client_credentials` must declare at least one granted permission
  covered by the configured scopes. Token requests that cover none of those
  permissions fail with `invalid_scope`; module availability is still checked
  when accessing the API.
- `first_party` and `embedded` apps are not created manually.
- both admin UIs display whether an app is manual or `managed by config/manifest`.

For deeper architecture notes, see [OAuth2 App Connections](../concepts/plan-oauth2-app-connections.md).
