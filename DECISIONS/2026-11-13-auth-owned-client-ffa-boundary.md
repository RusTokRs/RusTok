# Auth-owned shared client FFA boundary

- Date: 2026-11-13
- Decision status: Accepted
- Implementation status: In progress
- Owners: Auth module / Leptos host composition
- Extends: [HttpOnly session migration](./2026-09-27-leptos-httponly-session-migration.md)
- Supersedes: frontend package ownership only in the HttpOnly session decision
- Superseded by: None

## Context

The platform has moved domain UI behavior to module-owned FFA packages. A generic
`leptos-auth` library nevertheless owned Auth's shared client lifecycle, while
Auth's admin package and the storefront both consumed it. Moving that code into
admin would couple storefront to admin; importing the server-heavy Auth backend
into WASM would couple browser code to storage and runtime implementation.

## Decision

Auth owns one browser-capable shared client package, `rustok-auth-ui`, under
`crates/modules/rustok-auth/ui`. It exposes framework-independent `core` and
`model`, a selected `transport` facade, and `ui::leptos` bindings. Auth admin
owns its pages and locales separately. Both hosts and other module packages use
the same Auth client boundary. This package does not create a storefront route.
The old library has no implementation, package or compatibility alias.

## Sources of truth and ownership

The Auth backend remains authoritative for credential and session validity;
RBAC and the relevant owner enforce authorization. `rustok-ui-auth` remains the
single framework-neutral client value/expiry library, used through the Auth UI
model. The Leptos provider holds a transient projection, not an authority.
The shared UI package does not depend on the server-heavy Auth backend or either
host/admin package. Hosts compose validated request snapshots and enable the
correct CSR, hydrate or SSR features.

## Invariants

- There is one Auth client provider implementation and one shared value contract.
- A Storefront document requiring both Blog and Cart/Product islands selects
  one combined feature-selected WASM artifact when both asset features are built.
  Separate roots receive the same Rust context; single-island documents keep
  independent artifacts. The host disposes consumers before the Auth owner.
  No token or identity is transported between WASM instances. This source
  implementation still requires combined build and mounted evidence.
- Cookie/session wire names and native and GraphQL/cookie paths are preserved.
- A client scope or unverified JWT payload is never server authorization.
- The prior HttpOnly, CSRF, and production cookie-security targets remain in force.
  HttpOnly alone neither prevents XSS actions nor makes browser access tokens secret
  from scripts; deployment behavior must be verified separately.

### Allowed states

A verified session or explicitly established anonymous scope can be projected to
UI consumers. Failed or pending transitions remain unverified; retained identity
may be used only for explicit recovery.

### Forbidden states

Do not introduce parallel providers, duplicate Auth models, a legacy library alias,
server-side policy in the browser, or a storefront dependency on admin. Never
interpret an ambiguous cookie or transport failure as proof of a guest identity.

## Non-goals

This decision does not certify browser/service behavior, add a storefront login
page, change the Next.js implementation, or redefine server authorization.

## Data, transaction, and concurrency boundary

No new database or persisted credential format is introduced. Cooperating
Leptos CSR and hydrate providers hold one origin-wide exclusive Web Lock
across admission, network I/O, response processing and projection publication.
The existing non-secret storage epoch changes at transition start and finish
under that lock; a queued user intent must observe the same epoch at admission.
Only an initially unbound mount may use cold admission: pin the original public
tenant and epoch, allow a cooperating cold cohort or same-chain refresh, and
exchange the cookie under the lock after the winning transition settles. Explicit
account changes, pending/uncertain logout and failed transitions fence that
admission. Ordinary browser refresh requires an observed canonical lineage.
The document lease still fences dropped or disposed providers. Neither lock
cancels already-sent requests nor constrains unrelated scripts or SSR navigation.
A provider refuses stale refresh/logout/revalidation intents when its observed
epoch differs. A new, internally scheduled reconciliation is permitted only for
a previously verified pair and a successful same-chain epoch; explicit sign-in
or a document reload can establish a new identity. Failed
sign-in in a stale document does not adopt the current epoch. Every explicit
login/register retires the former pair and logout recovery before start publication;
a failed switch cannot silently renew that actor. The new receipt must match the
requested tenant and contain a canonical session ID and nonempty subject. Foreign
invalidation retires obsolete logout retries. Providers without a fixed host tenant
still fence their observed session against the public tenant metadata. The Auth backend
retains session rotation and revocation transaction ownership.

## Context dimensions

Tenant and authenticated principal remain authoritative at the server. Hosts
supply their resolved public tenant and validated request snapshot; the browser
must not silently borrow another tenant. Channel and locale are not introduced
by this client lifecycle boundary.

## Events and projections

Non-secret browser notifications let cooperating consumers invalidate projections.
Auth providers subscribe to the existing custom event, storage, focus and pageshow
notifications and compare the actual storage epoch, not the event's stale payload.
Foreign transitions clear usable provider projections without automatically adopting
another identity. The existing epoch encodes a random continuity nonce and a
pending/ready/blocked phase, with distinct logout-pending/logout-blocked/signed-out
phases; no identity or credential is persisted. Only verified lineage-bound
refresh completion authorizes reconciliation of the previous projection. The cold
transition has a distinct phase and a random discovery witness. This witness
changes on unbound exchange and survives subsequent bound refresh; a peer whose
witness differs must prove its original session through the expected-lineage
refresh endpoint, never merely revalidate its old access token. The cold cohort
started after a terminal epoch is seeded by the terminal stamp nonce, not the
retired identity chain. A previously verified peer can
reconcile its own retained identity under the origin lock after a ready notification:
revalidate the still-usable bearer with the owner or use the expected-lineage
refresh path when expired, then recheck tenant, subject, session lineage and exact
epoch before publication. Pending or blocked epochs never authorize recovery.
Account changes and logout break refresh continuity. Explicit logout retains the
previous chain solely to correlate a presentation hint, including same-target retry.
A confirmed logout hint may offer sign-in for the matching tenant/chain, but never
establishes a verified guest scope or adopts a foreign epoch. In-document completion
notifications follow local publication; failed publication fences the epoch if
still current. Cross-document reconciliation remains origin-lock protected. Reconciliation does not replay stale
UI intents or publish another cookie transition for a usable bearer. Shared browser storage publishes an atomic verified user/session
pair tagged by the exact completed epoch; readers reject mismatched or unavailable
epochs even before a notification arrives. The authenticated native client
requires that pair and rechecks the epoch before dispatch. These notifications
are neither durable outbox events nor authorization. Scope stamps cannot prove
server state or revoke a request already sent. A refresh response cannot change
the projected tenant, user or session lineage.

### Protected SSR document handoff

The Auth provider owns a comparison-only, document-specific binding between
its server-verified projection and the independently restored browser
projection. The host supplies the existing unique document nonce. The
binding is an opaque SHA-256 digest of tenant UUID and slug, direct session
lineage, actor and full projected user state (permissions in canonical set
order), domain-separated from credential recovery and CSRF. Do not include
the access/refresh token, retry proof, raw session UUID or user snapshot in
the handoff marker. A usable rotated bearer for the same direct lineage
may match, but pending, expired, uncertain or foreign authority must not.

The marker is neither an authentication assertion nor a new lifecycle;
reading or parsing it cannot restore Auth. The browser independently
verifies the cookie through its existing provider before comparing the
marker. A successful comparison captures the exact local Auth generation.
The initial HTML/data must be discarded on the first mismatch, disposed
scope, or owner-policy/revision invalidation; a retired observation cannot
be reactivated. The host must not re-admit discarded initial data. The Auth-owned
`DocumentAuthHandoff` observes the existing provider's settled initial
restore once, exposes the still-current local observation and permanently
retires on mismatch or a subsequent generation/projection change. It
does not start its own restoration or read browser storage for identity.
This comparison does not authorize actions or replace current native request
authority, module admission, or record freshness checks. It is not a
license to expose unauthenticated HTML or persist data in browser storage.
Keep protected documents private/no-store and ensure a noninteractive
boundary until confirmed. The existing cookie transition and retry rules
remain unchanged. The native host owns continuation of the exact admitted
direct request across asynchronous document resources. The shared native
read scope operates on the original lifetime and credential ceiling, not
the UI snapshot or a new grant resolution; validate both before and after
polling the owner read, and discard the result on refusal. The host still
validates before releasing the entire buffered document. This is not
credential serialization, a command grant, or a substitute for owner
module-policy and data-revision freshness. The Modules-owned policy
projection for an initial document binds the actual enabled slug set and
owner policy revision together with the bracketed durable composition,
lifecycle cursor and static intent generation, tenant and document nonce.
Disabled identities, denial reasons, and raw durable revisions remain
private. Cached or unimplemented observations fail closed. The native
browser read independently resolves that projection only under the
restored direct session and original document nonce. It compares with the
SSR value once on the deferred bootstrap; a protected owner read is
bracketed with a second comparison. Unavailable or changed policy retires the Auth handoff
without revoking the current session. Even disable/re-enable that restores
identical effective availability is a changed observation. This is a
point-in-time comparison, not a transaction fence or grant. A protected
render must use the exact bound policy projection. The owner read comparison
is a native-only typed `DocumentReadProjection<T>` produced within the same
`NativeReadScope` as the original owner query, not a second query or raw
table digest. The document nonce, trusted tenant/direct actor/session,
owner module and operation, requested and fallback locale, input and entire
ordered read result define its canonical binding. Generated local and FBA
Admin list/detail adapters share the ordinary owner reads; the additional
comparison operation is no-store and requires direct native admission.
Initial resource reuse requires both the fresh binding and exact originally
rendered wire value to match (canonical serialization, not a consumer's
possibly lossy domain equality), as well as current Auth and Modules
observations. Scope refusal discards the whole read. This is point-in-time
comparison, not authorization or a transaction fence.

Embedded protected content rendering is explicitly opted in by the owner's
`provides.admin_ui.protected_document_subpath` and exported
`read_admin_document` callback. The selected host accepts only the exact
registered child URL without a query string in this first profile.
The original native request pre-reads the exact projection and the normal
App uses the admitted policy and exact request-local owner seed. SSR may
re-read that same seed while resolving Suspense; if the route does not
successfully read it, discard the response. The private HTML is initially
hidden/inert and the data payload is not a Leptos serialized resource or a
credential. The browser independently restores Auth under one retained
owner, compares policy, then the native owner projection, then re-observes
policy before reusing HTML. A stale, unavailable, malformed or mismatched
observation (including one changed during comparison) retires the handoff,
removes the initial DOM and data payload, and mounts the ordinary fresh
App with the retained Auth owner. The hydrated owner page consumes the
matching seed once; filter, refresh and Auth scope changes fetch fresh
data. This is point-in-time comparison, not a transaction fence. Other
routes remain deferred; release packaging remains outside this profile.
Actual mounted protected DOM identity/retirement acceptance is recorded
in the scaffolding plan, not implied by the implementation alone.

## Failure semantics

Malformed, foreign, duplicate, rejected or uncertain credentials fail closed;
logout/refresh uncertainty remains retryable and is not silently confirmed.
The direct-cookie endpoint's absence/rejection ambiguity remains explicit.
Direct browser Fetch refuses redirects; hydrate server-function redirect behavior,
late noncooperating cookie delivery, server-side expected-lineage admission is source-wired; mounted multi-root/tab and native request verification remain open. Same-identity peer refresh reconciliation is source-wired for previously verified
providers. Confirmed foreign logout presentation is source-wired without guest
admission. Cooperating concurrent cold restoration is source-wired with pinned
tenant and bounded lock admission. Direct-cookie denial remains unconfirmed for
other mounts; native explicit absence is checked independently. Mounted browser
convergence, mixed-version execution and noncooperating cookie delivery remain open.

## Migration and cutover

Move the existing implementation and tests into the owner package, update all
consumers and mode features together, and retain only a retirement description
for the old package. Existing wire names and stored tenant hints are not renamed.
The frontend package placement of the earlier ADR is superseded; its session and
security requirements are not. No compatibility path remains.

## Alternatives considered

Retaining a generic framework library obscures the domain owner. Re-exporting it
from Auth preserves the same split ownership. Putting the provider in admin makes
storefront depend on an unrelated surface. Linking the server backend into WASM
introduces server/storage dependencies. All are rejected.

## Verification

Locked native Auth default/SSR tests, the public contract and the Auth admin SSR
check passed on cutover commit `5ce7c6c` in [CI run 43575756113](https://github.com/RusTokRs/RusTok/actions/runs/43575756113).
Auth and Auth admin CSR WASM and the Product buyer island with Auth hydrate also
passed. Both full host builds, the standalone hydrate graph fence and the new SSR
rendering contract still need results. Exercise mounted provider, SSR hydration, native and
direct-cookie login/refresh/logout, tenant mismatch, multiple providers, tabs,
dropped futures and real services before rollout. The Auth plan and Page Builder
backlog retain the outstanding gates.

## Consequences

Auth owns a reusable cross-surface capability without a parallel runtime. The
migration is a source/API cutover, so repository consumers must update together;
external source consumers require a coordinated update. Static guards and pure
state tests alone do not establish runtime parity or production readiness.

The provider now forwards the expected session ID for cookie mutations when
a session is projected. This is checked against the credential under Auth
lifecycle fences; it is not authorization. Startup discovery and unrelated
low-level callers without an expected identity remain credential-only. See
[refresh recovery ADR](./2026-11-26-session-refresh-retry-proof.md).
