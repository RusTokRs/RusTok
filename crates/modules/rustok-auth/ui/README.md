# rustok-auth-ui

The Auth module's shared FFA client/session boundary for both Leptos admin and
storefront. This is an Auth-owned capability package, not a separately mounted
storefront route or another authentication runtime. `rustok-auth/admin` owns
the admin pages; the backend `rustok-auth` package owns server-side auth and is
not a dependency of this browser-capable package.

See [CRATE_API.md](./CRATE_API.md), the [Auth client ADR](../../../../DECISIONS/2026-11-13-auth-owned-client-ffa-boundary.md), the [Auth plan](../docs/implementation-plan.md),
and the FFA [architecture](../../../../docs/UI/module-package-architecture.md),
[implementation](../../../../docs/UI/module-package-implementation.md), and
[verification](../../../../docs/UI/module-package-verification.md) guides.

## Layers and composition

- `core`: framework-independent cookie inspection/formatting and the unverified
  session-lineage parser. They do not authorize requests.
- `model`: the Auth client lifecycle scope plus canonical framework-neutral
  `rustok-ui-auth` user/session/error values; do not define duplicate models.
- `transport`: the single facade selecting native `#[server]` or GraphQL/cookie
  adapters according to the build profile; server-side policy stays in Auth.
- `ui::leptos`: the one context/provider, hooks, route guards, browser storage
  and authorized server-function client shared by both hosts. Rendered Auth
  pages and locale bundles remain in `rustok-auth-admin`.

Clients import the appropriate layer (`rustok_auth_ui::ui::leptos`, `::model`,
`::core`, or `::transport`). Dependency features `csr`, `hydrate`, and `ssr`
must propagate from every consuming package; they select one path rather than
a runtime fallback. Native SSR needs the `ssr` feature and a validated
request-scoped snapshot supplied by the host. The standalone storefront CSR entry
wraps both its shell and module routes in this provider; its Product and Blog islands
also use it. Both Storefront SSR render branches mount the Auth provider and
inherit the request-scoped snapshot from the host Owner. The shared SSR adapter
requires an already resolved tenant slug and UUID for Storefront, rejects foreign
or ambiguous cookies before exchange, and checks the returned direct JWT projection
against tenant UUID and subject. An empty snapshot is not proof of absent credentials.
Standalone Storefront startup still needs owner runtime/tenant-policy composition.
These paths still need mounted verification.
Next/React has an independent UI implementation; this migration does not claim
runtime parity with it.

Native credential server functions use the `/api/fn/auth/` namespace.
The four browser cookie transitions (login, registration, refresh and logout)
require exactly one `Sec-Fetch-Site: same-origin` before any upstream request.
The host's document SSR exchange is separate and continues to admit navigation
under its request-scoped snapshot policy. Direct-cookie REST admission is unchanged.
The server uses Leptos's registered POST paths to apply the shared Auth
ingress budget before a relay forwards the request. Read-only current-user
and the general GraphQL relay stay on the general API budget.

Direct Leptos browser requests for public email verification, password
reset confirmation and invite acceptance use Fetch's omit-credentials mode
while keeping same-origin enforcement. Session operations retain same-origin
cookie credentials. JSON REST writes and refresh require HTTP 200 and a valid
owner response before acknowledging success.

## Admin login discovery

`transport::login_tenant` takes the public host decision from the embedded
request or reads `/api/auth/login-options` without credentials. Browser
requests stay on the page origin. This decision supplies a form value only.
Session validation and the browser transition rules still apply.

## Host-resolved public tenant binding

`AuthProvider` accepts optional `tenant_slug`. Before browser silent refresh, it calls
`storage::bind_request_tenant`: a missing public tenant may populate the existing canonical
`ADMIN_TENANT_KEY`, but a foreign existing tenant/session is never overwritten. Failed binding
refuses restoration and subsequent credential transitions in that provider,
clears its local projections without changing another provider's identity, and
requires a correctly bound mount. A bound provider rejects foreign credential
intents and rechecks tenant metadata before dispatch and transition publication.
Malformed or unreadable stored tenant metadata is not treated as absence.
It issues no credentials,
creates no auth storage key/protocol and does not invent an SSR session. Browser native headers
read the epoch-verified canonical auth pair; absent or invalid metadata refuses before IO. SSR hosts
must validate and supply their own auth snapshot where required; native Product reads use the
validated Axum request context. Browser header mutation uses the fallible
`web_sys::Headers` obtained from the Leptos request wrapper. The gloo convenience
setter returns unit and throws; it cannot implement this error contract.

## Protected SSR document handoff

For SSR and hydrate builds, use `AuthContext::document_binding` to derive an
opaque comparison marker from the current verified direct session, the host's
existing document nonce, tenant UUID/slug, session lineage, actor and projected
user state. The browser must independently restore the cookie; a marker is
not identity, a credential or permission to call an owner. No raw bearer,
refresh credential, session UUID or user projection is included in the marker.
A changed tenant, lineage, actor, role, permission set, account projection,
expired session or unverified scope refuses matching. A rotated usable bearer
for the same lineage matches. After restoration settles,
`admit_document_binding` captures the exact current Auth generation.
`DocumentAuthAdmission::is_current` rechecks the same provider and projection;
a false result retires the handoff permanently. Hosts must drop the data
rather than re-admit it and must retire it independently on owner policy or
revision invalidation. Do not serialize the admission or store the marker.
The contract uses only public comparison hashing in hydrate; SSR-only cookie
seed, MAC and credential-generation logic remain server-side.
The browser host uses the Auth-owned `DocumentAuthHandoff` under the same
provider as its interactive App. The observer waits for initial restoration
to settle, then accepts or permanently retires the document exactly once;
after admission, a scope generation or projection change retires it even if
a later valid observation looks identical. A malformed marker is retired
without attempting comparison. The host can explicitly retire on a module
policy or data-revision mismatch. It never grants access or initiates a
second cookie restore. The admission itself, not a DOM diagnostic, is the
comparison evidence.

This is the Auth prerequisite, not embedded protected-document acceptance.

## Client auth scope and outstanding verification

The provider exposes a non-secret generation and marks it unavailable during
transitions. Both CSR and hydrate use the same exclusive origin-wide Web Lock
through admission, I/O and publication. The existing localStorage epoch
changes at start and finish, and queued user intents recheck the exact epoch at
lock admission. Only the initially unbound mounted provider has cold-start
admission; it pins the public tenant and original epoch at mount and may wait
through a cooperating cold cohort or same-chain refresh. It performs its own
server cookie exchange under the same lock, not a replay of a stale command.
Auth providers subscribe to the existing custom event, storage, focus and
pageshow notifications. Foreign epochs immediately invalidate usable projections.
A successful same-lineage refresh may reconcile a previously verified pair; an
identity change, logout, failed/abandoned transition or malformed epoch never
adopts a foreign identity. Explicit sign-in or reload can establish a new scope.
Explicit login/registration retires the previous user/session and logout recovery
before its start notification; a failed switch remains unverified and cannot
silently renew the former actor. Successful credential receipts must match the
requested tenant and contain a canonical session ID and nonempty subject. A foreign
invalidation retires the old logout retry. Even an unbound Admin provider checks
its observed session tenant against the public tenant metadata. Shared
memory contains one verified user/session pair tagged with the completed epoch;
all readers refuse stale epochs synchronously. Authenticated native functions
refuse absent credentials rather than falling back to ambient cookies, and
recheck epoch before dispatch. Refresh must preserve tenant, subject and session
lineage. Failed logout retains provider signals only for explicit retry, not
verified memory. The document lease still poisons an abandoned transition.
No token, identity or proof enters localStorage. The existing epoch key carries
an opaque random continuity nonce and pending/ready/blocked phase, plus
identity-pending, cold-pending/cold-guest and logout-pending/logout-blocked/signed-out.
An unbound discovery also changes a random discovery witness, retained through
subsequent bound refreshes. It does not assert identity continuity: a previously
verified peer observing a changed witness must refresh with its exact expected
session ID, even if its old access token is still usable. A logout hint also
requires matching discovery witness. No identity or credential is persisted. A peer retains its old pair privately
while unverified, then under the Web Lock rechecks tenant, subject, canonical session
lineage and exact epoch. A still-usable bearer is revalidated by the owner without
another cookie rotation; expired access uses expected-lineage refresh. A current-user
read cannot lift an existing email-verification restriction. Duplicate notifications
are coalesced per epoch; transient read failures may retry on focus/pageshow.
Confirmed peer logout now offers sign-in only for the previously observed chain
and tenant, without adopting its epoch or establishing a verified guest scope.
Pending/failed logout does not establish sign-in evidence. A later account change
or tenant mismatch retires that hint; a same-target logout retry preserves the
presentation chain. The finish notification is dispatched in-document only after
local publication; failed publication fences the finished stamp when still current.
Concurrent cold restoration is source-wired for cooperating providers starting
from the same admissible epoch (including an empty epoch and a newly seeded
cohort after a terminal epoch). Explicit account changes, pending/uncertain
logout, malformed epochs and failed transitions cannot extend that admission.
The mount requires a canonical discovered session ID, matching tenant and
nonempty subject; ordinary browser refresh without known lineage refuses.
Native explicit cookie absence may establish guest independently; direct 401
remains a denial, not a guest observation or permission to rebase another mount.
Late noncooperating cookie delivery, mixed-version mounted browser behavior,
SSR navigation, and runtime multi-tab convergence remain open.
Backend authentication and authorization remain authoritative.

Access-token request admission now uses the same safety window as restoration
in both provider and storage-backed bearer readers. Native authenticated
server functions also require the verified user, refuse email-verification
pending identities, and recheck the exact usable session before dispatch.
Expired access does not clear the retained lineage or imply refresh-cookie
revocation. Source regression added; native/WASM checks and mounted expiry,
refresh and logout verification have not been run.

Independent WASM instances have separate Rust memory. The origin epoch and
document lease fence competing transitions without sharing credentials across
those instances. Tenant-binding and Cart bearer-refusal source regressions
are unrun.

Compatible nested AuthProvider mounts inherit the existing owner and do not
register another restore effect, refresh timer or browser listener. Unrelated
storage events are ignored; repeated foreign invalidation does not churn an
already cleared scope. Deferred startup refuses a scope already changed by
another action, and the periodic refresh skips stale or pending scopes.
These source changes do not join distinct WASM instances.

SSR host bootstrap selection avoids starting Cart/Product solely because
the generic shell has a Cart anchor. When both enabled surfaces actually mount
and both asset features are built, the combined Storefront WASM profile installs
the canonical provider under one explicit Leptos Owner and injects its context
into both roots. The host disposes both consumers before that owner; no bearer
or user crosses a JS event or shared browser storage. Single-island documents
retain independent bundles. Cold-start admission coordinates cooperating browser
providers but does not share credentials or ownership across arbitrary independent WASM instances. Compilation and mounted verification
of the combined profile are unrun.

Full host checks and mounted-provider verification remain open. Standalone state-machine tests do
not prove the browser protocol. The Blog reference plan records earlier bounded package/WASM
compilation, not validation of this change.

The native BFF classifies an absent refresh cookie separately from malformed, duplicate,
foreign, rejected or unreachable credentials. Only explicit absence with no existing session
can establish a guest scope. The direct-cookie endpoint currently uses the same HTTP 401 for
absence and rejection, so its client fails closed instead of guessing. Native logout now forwards
the validated refresh-cookie value only server-to-server to the idempotent cookie-session logout
endpoint, refuses redirects, and clears the BFF cookie only after a confirmed response. A failed
logout retains the in-memory identity for explicit retry but leaves the client scope unverified;
admin callers display failure rather than silently treating it as a guest. Direct-cookie logout
also requires the API's explicit `ok` response rather than accepting any 2xx body. Direct-cookie
session operations reject a cross-origin API before sending and reject a changed final response
URL. The direct WASM Fetch path now rejects redirects before following them. These changes need real-service and mounted UI verification, including cross-tab
refresh/logout races. Admin SSR
inspects every Cookie header and preserves the cookie on an unclassified exchange failure; it
still renders an anonymous snapshot on failure, not proof of guest identity.
The Leptos admin route distinguishes checking, admitted, verification required,
sign-in required, and unconfirmed restoration. Only admitted mounts protected
content. A definitive renewal denial can request sign-in for that observed
generation; transient and conflicting outcomes stay on the original URL with
a reload action. The no-script host renders recovery links rather than a
permanent spinner. An empty SSR snapshot remains unconfirmed, not guest proof.

Leptos sign-out marks its in-flight intent on the provider before dispatch.
The protected shell can unmount without losing the outcome. After an
unconfirmed response it hides protected content and suppresses background
restoration in that document. Manual retry is offered only for retryable
failures and the unchanged tenant/session and scope; a conflict never
retargets the operation. Successful sign-out or confirmed credential sign-in
resolves the intent. Reload starts a new document and is not confirmation
that an earlier logout succeeded.

Native login, registration and rotation (including document SSR) set the BFF
cookie's absolute `Expires` from the Auth REST receipt's `refresh_expires_at`
instead of applying a host TTL. A missing, invalid or elapsed deadline
does not publish a new cookie. Deploy the Auth backend before separately
deployed Leptos SSR hosts; older backends omit this required receipt field.

`AuthContext` exposes its user, session, loading and error signals through read-only methods
(`user()`, `session()`, `is_loading()`, and `error()`). The handles are private to prevent a
clone from pairing a replacement projection with the provider's scope. Host consumers must use
transition methods instead of mutating signals or the crate-private browser session writers; SSR
hosts supply verified state via `provide_server_auth_snapshot`. Reading or writing the former
public fields requires a source migration. This does not make client state an authorization
boundary or constrain unrelated scripts and tabs.

Direct-cookie and native session responses require a positive, representable
lifetime and a usable access-token expiry. The local deadline is the earlier
of the received TTL and the JWT `exp` claim; delayed responses cannot extend it.
The parsed claim only bounds the UI projection and never authenticates a user.
Native sign-in and registration validate the response before persisting the BFF
cookie. On restore, a missing, expired or near-expiry access session goes
through the existing cookie refresh path before attempting a current-user read.
Both REST adapters require an explicit success acknowledgment for invitation
acceptance and public recovery operations; GraphQL password-reset requests
require the mutation's success flag. Malformed responses do not report success.
Native REST server functions preserve the upstream HTTP status for failures
without reading or forwarding the upstream error body. Invalid success
acknowledgements are classified as a bad gateway response, rather than being
reported as invalid login credentials. Source regressions added, unrun.
The GraphQL current-user and password-reset request adapters use the shared
metadata-preserving transport. Known Auth extension codes distinguish an
unauthenticated caller, bad input, a quota response and an unavailable
rate-limit backend. HTTP error status codes are retained even when accompanied
by a reason phrase. Unknown GraphQL errors do not become an authentication
failure based on their message and are not automatically replayed.
These two Auth GraphQL requests refuse redirects in both native and browser
transports. The browser also omits ambient cookies and disables caching;
the current-user query uses only the explicitly supplied bearer credential.
Other modules retain their existing default GraphQL transport policy.

## Proof-bound native refresh (source implementation)

Native SSR/hydrate sign-in and registration generate an independent 256-bit OS
CSPRNG seed before the API call. The BFF retains it with the bare refresh token
and tenant in one canonical HttpOnly envelope. Upstream Auth requests carry the
slug as `X-Tenant-Slug`. Tenant-scoped SSR refresh also carries the independently
resolved tenant UUID as `X-Tenant-ID`. The server-only exchange derives
a distinct HMAC-SHA256 operation proof for each presented generation, forwards
only the bare token and proof, and retries an ambiguous upstream refresh once.
Both native and direct cookie transports treat HTTP 408 like a transport timeout
or 5xx: the request may have committed. HTTP 409 and 429 are not retried, and
login, registration and logout are never retried by this policy.
The same envelope works across replicas; it is not a browser-readable credential.
The shared client now attempts refresh rather than logout when access expiry
passes while a tab sleeps. Admin SSR excludes Auth server functions from its
own exchange and refuses to overwrite explicit handler cookie mutations;
cookie-bearing responses are private/no-store. Old bare BFF cookies are rejected:
stop old writers, revoke prior sessions and require a fresh sign-in before cutover.
Direct CSR uses the Auth-owned token/seed envelope. Its exclusive origin-wide
Web Lock serializes cooperating login/register/refresh/logout calls until
response parsing and bounded retry complete. The browser must support Web
Locks and AbortSignal.timeout in a secure context. Fetch uses same-origin
mode/credentials, redirect:error, no-store, and a 10-second timeout.
Storefront document routes now use the shared tenant-scoped SSR exchange;
assets and feeds are separate, HEAD and speculative/subresource requests do not
rotate, and credential-bearing documents cannot revalidate through ETags.
Admin excludes asset/health and non-document requests while retaining explicit
cookie-consuming native/preview paths. Late noncooperating response ordering,
standalone runtime composition, mounted expected-lineage verification,
mounted browser verification and real backend/replica failure injection
remain open.

Retained-session refresh/logout forwards the canonical non-nil expected
session UUID through the direct cookie or native BFF transport. A malformed
projected ID is rejected before I/O; a mismatch is rejected by the Auth
server before mutation. The native refresh adapter also checks the returned
lineage before persisting cookies. Discovery without a prior projection
remains credential-only; arbitrary late cookie delivery is not solved.

The standalone Admin document logout reuses native cookie-session revocation
with a required canonical expected session UUID and explicit tenant. The host
mounts the Auth-owned bounded POST handler and excludes it from refresh-snapshot
middleware. The handler checks same-origin document Fetch Metadata, rejects
explicit Authorization, never rotates the refresh cookie, and only emits its
deletion and a 303 sign-in redirect after owner confirmation. Rejected or
unconfirmed attempts do not clear the cookie or claim success. The existing
native RPC and browser-direct transports remain unchanged in purpose. Mounted
browser/replica verification is still pending.
