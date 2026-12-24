# rustok-auth-ui / CRATE_API

Leptos authentication context, protected route wrappers, BFF cookie management, and reactive token refresh hooks.

### Constants
- `ADMIN_TOKEN_KEY`: retired credential-storage key, purged by the canonical browser reader; tokens are memory-only.
- `ADMIN_TENANT_KEY`: storage key for tenant slug context.
- `ADMIN_USER_KEY`: retired persisted-user key, purged on browser access.
- `ADMIN_SESSION_KEY`: retired persisted-session key, purged on browser access.
- `ADMIN_REFRESH_COOKIE`: HttpOnly cookie name (`rustok-admin-refresh-v1`) for BFF session refresh.
- `AUTH_SCOPE_CHANGE_EVENT`, `AUTH_SCOPE_CHANGE_STORAGE_KEY`: non-secret lifecycle invalidations; neither is authorization or a cross-tab lock.

### Cookie and Session Helpers
- `RefreshCredential::parse(value) -> Result<RefreshCredential, RefreshCookieError>`: Strict, redacted BFF envelope `tenant.token.seed`; both secret components are canonical nonzero 256-bit hex. Bare cookies are rejected.
- `inspect_refresh_cookie_headers(headers) -> Result<Option<RefreshCredential>, RefreshCookieError>`: Inspects all Cookie headers; `Ok(None)` means absent, while malformed and duplicate credentials are errors.
- SSR-only `refresh_cookie_header(&RefreshCredential, RefreshCookieExpiry, secure: bool)`: Returns the HttpOnly envelope with an absolute `Expires` or rejects a deadline that elapsed before publication.
- SSR-only `transport::exchange_refresh_token_ssr(RefreshCredential, Option<&str>)`: Returns user, access session, rotated BFF credential and its owner-confirmed deadline; proof, seed and deadline never enter the serialized browser session payload.
- `clear_refresh_cookie_header(secure: bool) -> String`: Constructs expired `Set-Cookie` header to invalidate session.
- `session_id_from_access_token(token: &str) -> Option<String>`: Unverified payload parser extracting a session identifier; it is not authentication or a CSRF secret.

### Components
- `provide_auth_context(tenant_slug: Option<String>) -> AuthContext`: installs or reuses the canonical lifecycle in the current Leptos Owner. Host composition of disjoint mount roots in one WASM instance must retain that owner until every consumer is disposed; inject the same returned context, not a second provider.
- `AuthProvider(children, tenant_slug?)`: canonical context provider. An optional resolved host tenant binds only missing public tenant metadata; foreign saved tenants refuse. A nested mount with no new binding or the same explicit binding inherits its existing owner rather than starting another lifecycle; different explicit bindings are independently refused or validated. Separate WASM instances still require coordinated host composition; the combined Storefront profile uses one instance.
- `RequireAuth`: component wrapper requiring an authenticated session before rendering children.
- `ProtectedRoute(fallback)`: mounts private route views only in the
  `Admitted` state. The host renders all other `ProtectedRouteStatus` values
  via its fallback. Browser redirects are reserved for definitive sign-in
  or email-verification requirements; `Unconfirmed` stays on the current URL.
- `AuthContext::sign_out(scope)` requires the observed session lineage and
  the client scope captured by the rendered action. After an
  unconfirmed logout, `ProtectedRouteStatus::SignOutUnconfirmed` exposes a
  retry scope only for that same eligible target. Pass it to
  `AuthContext::retry_sign_out`; background refresh cannot undo the intent.
- `GuestRoute`: router wrapper restricting views to unauthenticated guests.

### Protected SSR document comparison (SSR/hydrate)

- `AuthContext::document_binding(document_nonce)` derives a document-specific
  `DocumentAuthBinding` only from an admitted, usable, direct Auth projection.
- `DocumentAuthBinding::as_str` / `parse` are the canonical lowercase digest
  representation for the HTML marker; neither is credential validation.
- Browser-only `AuthContext::admit_document_binding(expected, document_nonce)` compares the
  marker to the independently verified current provider after restoration.
  It captures the current Auth generation, does not create identity, and
  must be attempted only once for a document's settled initial data.
- `DocumentAuthAdmission::is_current` checks that exact provider/generation
  and projection; a false observation permanently retires the handoff.
  `retire` explicitly discards it on owner-policy/revision invalidation.
  Neither value grants backend access; the host must discard retired data
  and independently recheck module admission, record revision and native
  request authority. No token, raw session UUID or profile travels in the
  marker. This does not itself render or hydrate a protected document.
- Browser hosts use `DocumentAuthHandoff::start(auth, marker, nonce)` under
  the owner of the canonical Auth provider. It observes (does not initiate)
  restoration, attempts the comparison only when the owner settles, and
  supplies `Pending`, `Admitted` or terminal `Retired` status.
  `admission()` returns the still-current observation, checking the live
  scope even before the next reactive tick. `retire()` also permanently
  discards it on a separate owner-policy/data mismatch. The same document
  cannot admit again after a later valid credential transition.

### Reactive Hooks
- `use_auth() -> AuthContext`: retrieves the complete reactive authentication context.
- `use_current_user() -> Signal<Option<AuthUser>>`: retrieves signal of the authenticated user.
- `use_is_authenticated() -> Signal<bool>`: returns whether an active session is currently authenticated.
- `use_is_loading() -> Signal<bool>`: returns whether session restoration or login is in progress.
- `use_is_token_valid() -> Signal<bool>`: returns whether current access token is unexpired.
- `use_token() -> Signal<Option<String>>`: returns current access token string.
- `use_tenant() -> Signal<Option<String>>`: returns active tenant slug.
- `use_session() -> Signal<Option<AuthSession>>`: returns active session structure.
- `use_auth_error() -> Signal<Option<String>>`: returns latest authentication error.

## Platform Capability Bindings

- `core`: cookie/session helpers; `model`: scope and the shared `rustok-ui-auth` values.
- `core::canonical_session_id` checks the canonical non-nil UUID form used in
  client receipt comparison. This syntax check never authenticates an ID.
- `transport`: native, GraphQL and direct-cookie adapters behind a single facade.
- `ui::leptos`: provider, client, projections, hooks and route guards for both hosts.

## Domain Collaborations

- Auth backend owns credential verification, token issuance and authorization; the UI package
  never links the server-heavy backend. Admin pages use `rustok-auth-admin`; storefront and
  admin both consume this same client boundary, without either depending on the other.

## Minimum Contract Set

### Input DTOs/Commands

Session/user values come from the framework-neutral `rustok-ui-auth` package; the SSR host
supplies a request-validated `ServerAuthSnapshot`.

### Domain Invariants

See the client consistency and security boundaries below.

### Events / Outbox Side Effects

Lifecycle events are non-secret in-browser invalidation notifications, not durable outbox events.

### Errors / Failure Codes

Client operations return typed `AuthError`; a failed transition is not a verified guest.

## 2. Invariants & Business Rules
- **BFF Cookie Isolation**: Refresh tokens are stored strictly in `HttpOnly; SameSite=Lax` cookies; browser client scripts cannot read refresh tokens directly.
- **Native cookie RPC admission**: `ui::leptos::ssr::is_same_origin_rpc(&HeaderMap)` requires one exact same-origin Fetch Metadata value. The Auth native login/register/refresh/logout adapters and standalone Admin cookie-consuming POST middleware use this check before cookie exchange; it does not replace handler-specific CSRF or owner authorization.
- **SSR ownership**: `ServerAuthSnapshot` is request-scoped input validated by the host, not a session inferred by this library. Browser restoration and SSR/hydration parity require mounted verification.
- **Client scope**: `ClientAuthScope` and `AuthContext::client_scope` expose a non-secret, fail-closed transition generation. Both CSR and hydrate hold an origin-wide Web Lock through the full transition; queued user intents compare the exact captured epoch at admission. An initially unbound mounted provider alone may await a cooperating cold cohort under the same lock, using its mount-pinned tenant and epoch. A discovery witness change requires existing peers to refresh with their expected lineage; ordinary browser refresh without an observed lineage refuses. Auth providers subscribe to foreign custom/storage/focus/pageshow notifications and refuse stale refresh/logout/current-user intents. Shared memory publishes one verified pair tagged with its completed epoch and checks it on every read. A settled same-chain epoch can trigger a new locked reconciliation of a previously verified identity; it cannot replay a stale UI intent or adopt another actor. A confirmed same-chain peer logout can offer sign-in without granting a verified guest scope; failed/pending logout cannot. In-document completion notifications follow local publication. Explicit sign-in or reload can establish a new scope. Login/register clears the former identity and logout retry before start, and checks tenant, canonical lineage and nonempty subject in the returned receipt. A failed switch does not restore the previous pair. Foreign invalidation retires prior logout recovery; unbound Admin projections also check their observed session tenant. These fences do not cancel an already-sent request or coordinate SSR navigation; owner/server authentication and CSRF checks remain authoritative.
- **Read-only projections**: `AuthContext::{user,session,is_loading,error}()` return stable `ReadSignal` handles; fields remain private so a clone cannot rebind a projection while retaining the verified scope. Only transition methods and request-scoped SSR snapshot may set identity. Browser session mutation helpers are crate-private. Callers of the former public fields must migrate to accessor or transition methods. `get_token` and `get_tenant` return no value while the scope is pending or unverified, even when an old identity is retained for retry; this is a client consistency rule, not authorization.
- **Confirmed name receipt**: `AuthContext::accept_account_name` applies only the canonical name from an Auth mutation receipt for the active actor and captured ready scope. It updates the matching in-memory browser projection without changing the session, tenant, epoch, email, roles, or permissions. It never authenticates the receipt or substitutes for server authorization.
- **Confirmed mailbox change**: `AuthContext::reconcile_account_email` reads the Auth user's current record using the original ready scope after an acknowledged change. Only a matching actor and exact observed mailbox update the email display. It does not refresh cookies, change scope, or copy unrelated fields into the provider.
- **Tenant context**: Host tenant binding refuses to overwrite a different, malformed or unreadable canonical browser tenant. A failed binding leaves the provider permanently unavailable without exposing the foreign snapshot; a correctly bound provider rejects foreign sign-in/up intents and checks its binding before transition admission and publication. Server-side validation remains responsible for tenant isolation, including other roots and tabs.

## 3. Error Handling & Edge Cases
- Native SSR refresh derives a generation-specific HMAC proof from the independently generated HttpOnly seed and retries one ambiguous upstream outcome without changing inputs; preserves 409. Access expiry schedules refresh, not implicit logout. Direct CSR derives its proof at the cookie REST owner, and coordinates cookie mutations with an exclusive browser Web Lock. Old bare BFF sessions require coordinated revocation and new sign-in.
- Native refresh returns an explicit absence only when no BFF refresh cookie exists. Malformed, duplicate, foreign-tenant, rejected and transport-failed credentials leave the client scope unverified; the direct-cookie 401 does not distinguish absence from rejection.
- `transport::refresh_session` returns `Result<Option<(AuthSession, AuthUser)>, AuthError>`; `None` is the explicit native absence, not a failed credential.
- Native sign-out uses the API's idempotent cookie-session logout contract over a redirect-disabled server-to-server request. It preserves the BFF cookie and local identity if revocation cannot be confirmed, and leaves the scope unverified for explicit retry. Cooperating hydrate/CSR providers share the origin-wide lease; noncooperating responses and SSR navigation remain outside it.
- Direct-cookie sign-in, registration, refresh and sign-out require a same-origin endpoint and the same final URL. WASM Fetch rejects redirects and uses no-store and a 10-second AbortSignal. The exclusive origin-wide Web Lock is retained through parsing and one ambiguous refresh retry; admission is bounded at 25 seconds. Missing secure-context browser capabilities fail closed. Sign-out requires a 2xx response containing `status: ok`; an HTML response or unexpected payload is not confirmation. The provider additionally checks the queued epoch and its own scope, including after network completion; the network lock alone is not authority.
- `user()` and `session()` can still expose a retained identity on local failure for explicit recovery. Foreign notifications clear those signals. `is_authenticated` requires a ready scope and unexpired session. Provider and storage bearer readers refuse access within the shared refresh safety window and for email-verification-pending users. Storage-backed native requests require the verified atomic pair and recheck the usable session and epoch immediately before dispatch; missing or expired credentials fail before I/O. The wasm Leptos browser client captures session and epoch synchronously when creating the send future, then rechecks both before dispatch; the non-wasm trait implementation only delegates to the standard browser client and does not perform browser admission. The retained raw session remains available for refresh and logout lineage checks. Refresh rejects a changed tenant, subject or lineage. Low-level transport calls do not carry a provider intent; arbitrary queued application requests and noncooperating cookie changes remain separate gates.
- Browser refresh failures and the mounted notification/lease and logout-recovery behavior need integration verification; a failed transition is not a verified guest.

## 4. Security & Isolation Invariants
- `HttpOnly; SameSite=Lax` cookie flags enforced in `refresh_cookie_header`.
- `Secure` cookie attribute dynamically toggled based on deployment environment (HTTPS).
- SSR hosts must validate snapshots and keep them request-scoped; the plain snapshot type alone does not enforce isolation.

## 5. Contract Tests & Verification
- `src/model/scope.rs`: standalone lifecycle state-machine tests; they do not exercise the provider or browser lease.
- `src/contract_tests.rs`: package metadata, cookie serialization/deserialization and session ID extraction.
- `tests/shared_client_contract.rs`: public value identity and cookie wire contract; the new SSR case renders host-supplied test snapshots in separate owners and still needs a locked run.
- The current browser-provider, cross-provider and network/cookie behavior still requires mounted verification.

- Expected-lineage admission: retained-session provider refresh/logout sends
  `x-rustok-expected-session-id` through CSR/native server functions. The
  unverified ID parser is only for comparison; the backend checks the
  credential against the tenant lineage before mutation. Native refresh
  refuses a mismatched response before writing the BFF cookie. Missing
  projected sessions use startup discovery; malformed projected IDs fail
  closed. The native server function wire signatures change together with
  hydration assets; deploy matching builds.

- SSR host helpers: `ui::leptos::ssr::verified_snapshot_from_headers` accepts
  explicit `SnapshotTenant::CookieScoped` (Admin) or `RequestScoped { slug, id }`
  (Storefront); the latter requires an independently resolved tenant. It relays
  a successful exchange as a sensitive header, refuses ambient credentials
  when Authorization is present, and preserves credentials on rejection.
  `is_document_navigation` requires a non-speculative GET and rejects duplicate
  Fetch Metadata mode/destination fields or an explicit non-navigation mode.
  If destination is absent, it falls back to the HTML Accept types. The Admin
  preview GET also rejects speculative requests via `is_non_speculative_get`.
  Storefront document cache variants include the admission headers.
  `mark_private` and `apply_snapshot_cookie` share cache policy and explicit
  handler cookie precedence.
