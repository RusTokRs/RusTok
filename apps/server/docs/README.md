# Documentation: `apps/server`

The [tenant runtime profiles](../../../docs/operations/tenant-runtime-profiles.md)
describe installation binding and cache recovery. Only the exact public
`/api/auth/login-options` discovery path bypasses selection in the Auth
router. Credential routes continue to require an admitted tenant.
For anonymous fixed-site GraphQL requests, the language list comes from
the final HTTP admission. The site-wide prefix setting is loaded once per
locale snapshot. Failure keeps prefixed URLs for that request and allows
retry. Target-specific Channel URL rules still apply.

HTTP and GraphQL WebSocket preserve the complete tenant-admitted locale in
request and Channel context. The legacy system-message language enum is only
a rendering projection and cannot reject a valid runtime locale. Tenant
locale fallback uses the shared script-aware and regional-parent chain.
Mounted verification remains pending.

Deferred GraphQL WebSocket admission reads the authoritative Tenant locale
policy rather than pairing cached data with a current revision. The connection
lease binds the complete owner projection and existing local tenant version.
Every existing authority revalidation also reads the owner policy under a
bounded timeout; observed invalidation, drift or owner failure closes the
connection through the existing reconnect path. HTTP retains its coalesced
TTL cache. This adds an owner-policy read per WebSocket authority revalidation,
not per HTTP request; mounted runtime verification remains pending.

Tenant locale generation handles the shared platform-wide and wildcard keys
as global invalidations. An unknown or nil tenant coordinate also clears all
local locale snapshots before acknowledging the verified generation; it does
not leave unrelated policies stale or require a listener restart. Owner reads
have an enforced two-second I/O budget, including HTTP cache fills and
unready-listener bypasses. Event publication remains asynchronous after the
owner transaction; cache reconciliation does not promise transactional
cross-replica visibility.
Repeated HTTP Accept-Language fields share one byte/range budget and one quality order. Explicit query/header/cookie choices remain single preferences; otherwise the host tries ranked browser preferences against one tenant policy snapshot before using the site default. Browser negotiation retains canonical exclusions and ranked wildcards. The most specific named range controls exclusion, duplicate identities retain highest quality, and only unmatched enabled locales qualify for a positive wildcard. If every installed language is excluded, language negotiation remains advisory and the host serves the site default.

## Embedded Admin native document authority

The opt-in release package binds the embedded Admin hydration document to
one fingerprinted JS/WASM/snippet directory. An incomplete/malformed package
refuses the document; the fixed-name integration fixture is accepted only
in debug. Fingerprinted package files are immutable-cacheable; private HTML
remains no-store and unversioned CSS revalidates. A hash absent from the
current binary is 404, not a substituted current bundle. Mixed-version
rolling deployment still needs explicit previous-bundle retention/routing.

The explicit `embed-admin-hydrate` profile enters document admission only
inside the selected mounted Admin fallback, after the outer tenant and
anonymous HTTP admission. It never authenticates arbitrary HTTP/API routes
using an ambient cookie. Only a protected, non-speculative top-level GET
navigation may consume the Auth BFF refresh envelope; guest Auth routes,
assets, HEAD, frames, cross-origin navigations, explicit bearer and
ambiguous/foreign credentials do not. The verified exchange is pinned to
the resolved tenant UUID and slug. The host then presents the returned
sensitive bearer to the **same canonical HTTP auth middleware and native
request validator** used for server functions, not a local grant or JWT
payload interpretation. Identity/lineage mismatch refuses; projection
drift in account or effective permissions keeps the existing non-secret
bootstrap. The exact native credential, tenant, principal, effective
permissions and admitted scope are checked before the SSR host receives
its request-scoped snapshot and runtime. The effective native deadline
caps the UI access projection.

Auth REST, direct-cookie and GraphQL receipt publication now also
narrows transaction-issued grants by the same authoritative active module
policy as native admission, and computes the role display from that
effective set. This corrects the observed dormant-permission discrepancy
between a fresh Auth receipt and the current-user endpoint. It does not
rewrite persisted grants, change JWT claims or change refresh rotation.
The policy observation and the committed session are checked before
credential publication.

The selected authenticated response (including Leptos resource chunks)
is collected under the original request scope, bounded to 8 MiB, and
revalidated before release. Refusal discards the response; the owner-issued
rotated cookie still returns when the exchange completed and the document
response can be returned. It is
private/no-store. The existing CSP nonce binds both the Auth and Modules
policy comparison markers. The server captures the exact minimal policy
projection through the owner read inside the admitted request, without a
TTL cache; if unavailable it keeps data deferred. After independent Auth
restoration the direct native `admin/document-module-policy` read uses the
same owner port under `NativeReadScope`. It returns only the digest and
canonical enabled slugs, never raw owner revisions or denial reasons. Cookie
alone does not authorize that explicit API. Durable composition, lifecycle
cursor and static-intent generation invalidate continuity even when the
enabled set returns to its former value. Generated owner list/detail adapters have a
`NativeReadScope::observe_document_read` comparison contract that retains
the exact successful owner read only under the original admitted scope.
The explicit protected document route registration now prepares an exact
owner projection under that very scope before rendering the existing App
with the admitted policy. Only the exact declared child URL without query
participates; other routes use the deferred bootstrap. The complete
response is still revalidated before release. Browser preflight compares
Auth, policy, owner data and policy again before hydrating hidden/inert
HTML, or discards it and mounts fresh. Actual mounted acceptance is
recorded in the scaffolding plan.
The host publishes the shared server-only
`rustok_api::request::NativeReadAuthority` after canonical native POST
admission or after exact embedded document projection admission. Leptos
resource futures may run on another executor task; cloned request parts
alone do not carry the RBAC scope. The document provider captures the
original direct request state's shared invalidation/lifetime, restores it
around the actual owner read with host-global authority masked, and repeats
the canonical native HTTP validator before and after the read. No new
credential/grant resolution or lifetime owner is created. Missing authority,
changed request, lost session/grants/module policy or ended original scope
refuses; an already computed result is discarded. This is a read boundary,
not a mutation grant or an atomic transaction fence. The final buffered
document check remains mandatory. Default CSR and standalone scriptless SSR
remain independent.

## Native Cart dependency admission

The server exposes `mod-tax` and includes it in the default native commerce feature list. Cart selects Tax, Region and Fulfillment and its declared owner dependencies feed the existing installation preview, manifest removal protection and lifecycle validation. Existing snapshots without Tax need a reviewed composition upgrade; no automatic snapshot mutation or completed runtime proof is claimed.

## First-party catalog discovery

Additive preview shares the initial resolver, retains active entries and defaults, and binds review to the existing owner revision and manifest hash. Read-only recheck is not candidate admission. The trusted confirmation adapter uses existing owner operation admission, terminal receipt replay and the candidate enqueue transaction; it checks all new slugs against the shared native membership support policy, rejects no-op and blocked selections, and retains the serving composition. It does not expose a transport or authorize callers; those must use existing host build/module management policy. Local source evidence, physical build coverage and admitted deployment remain prerequisites.

`modules::manifest::builtin_module_catalog` enumerates first-party selectable modules independently of installed membership. `ManifestManager::catalog_modules` overlays installed specs and materialized owner package metadata; dependency selection continues to require actual package contracts. This exposes previously missing preset roots to the existing catalog without adding a new catalog transport or claiming support for unverified native builds. Source regressions are pending execution. See the [module presets plan](../../../docs/modules/module-presets-plan.md).

## Auth admin transaction settlement and request lifetime

User/invite and OAuth admin transaction checkpoints now require the exact
still-valid admitted credential evidence before and after the existing
transaction-local clock/signing-authority check. A successful locked
permission decision does not revive a request invalidated during later
writes, receipt reads or event publication. The check uses the original
context and task-local state, does not acquire earlier-ranked locks or
open a second connection, and precedes commit, including idempotent invite
settlement. Existing operator authority checks use the same helper.
A failed settlement leaves the transaction uncommitted; existing typed
pre-commit retries and no-retry-on-commit-error contracts are unchanged.
This is the last application-side admission checkpoint, not an atomic
fence against local invalidation after commit is submitted. The regression
injects terminal scope invalidation during a successful transactional event
callback and requires rollback of the invite ledger update. Sources unrun.

## Fresh access-token admission during RBAC invalidation

If the process-local RBAC epoch changes mid-admission, the server discards
the unbound credential and permission snapshot and retries admission once.
It revalidates the same token against live tenant, session, policy and
grant state. Repeated epoch changes or unavailable authority still deny
admission. An already admitted HTTP request or WebSocket lease never gets
a replacement permission snapshot through this retry.

## Request-owned lifetime for captured RBAC authority

The task-local admission wrapper now owns a non-cloneable RAII scope guard.
Completion, cancellation or unwind of its handler future terminally revokes
the shared state retained by captured artifact callbacks. Nested anonymous
masking and independent nested admission do not revoke the outer owner.
The WebSocket transport uses the same owner across stream polls, explicitly
revoking it on exit before close-frame and forwarder cleanup. Captured
callbacks only re-enter the existing state and never become its owner.
This covers request execution, not arbitrary streaming body production
after a handler returns or unmarked detached work. Already committed
effects remain committed; durable jobs must retain their distinct owner
authority, not a request capture. Focused regression sources are unrun.

## Connection-owned WebSocket RBAC validity

GraphQL WebSocket creates one shared validity state at authenticated
connection admission. Every stream poll re-enters that exact state, including
after an interval tick cancels an outstanding next() future. Revalidation
compares fresh observations with the immutable original snapshot and checks
its terminal validity; it never creates another state or revives an invalid
one. Failed auth/channel observations invalidate the state and the existing
authorization-changed close path denies further output. Captured direct
artifact callbacks share its invalidation flag; dropping the connection-owned
state revokes those captures. Pre-init polls explicitly mask outer authority.
This is connection-wide conservative invalidation, not independent operation
leases, generic task-local inheritance, or cancellation of a committed effect.
Regression sources cover cancelled polls and capture revocation on drop; unrun.

## Host response cookie security

The composed HTTP host now applies a final monotonic Secure-cookie policy
to all Set-Cookie fields, including native Leptos responses and embedded
storefront document refresh rotation. Production always requires Secure;
otherwise the existing request-trust resolver may require it for trusted
HTTPS proxy evidence. Raw Origin or untrusted forwarding cannot decide
the host policy. Existing Secure attributes are never removed, each cookie
field and its other attributes are preserved, and all values are marked
sensitive. This intentionally covers every host-issued cookie, including
deletion cookies, in full and registry/worker profiles. The host does not
rewrite cookie names, values, domain, Path, HttpOnly or SameSite, and this
is not CSRF protection. Independent standalone UI servers do not receive
this host guard. Cookie-based UI identity remains a projection, not a
native API principal. Regression sources are unrun.

## Native server-function HTTP admission

The canonical `POST /api/fn/*` dispatcher now requires an explicit,
coherent HTTP middleware admission before handing request parts to Leptos.
Authenticated admission reuses the original REST snapshot validation
(header digest, tenant, principal, task-local RBAC state, clock, signing
authority and durable credential/static/module evidence). It keeps the
same task-local state, rather than creating a replacement scope. Anonymous
admission must have no bearer or authenticated context markers and
explicitly masks any outer RBAC scope. Missing or partial evidence rejects
before dispatch, with a fixed error envelope. Module functions still own
their authorization and effect checks; this is a transport checkpoint,
not a transaction fence or a promise to propagate Tokio task-locals through
arbitrary spawned work. Standalone relays, independent module routes and
cookie-authenticated storefront document SSR are not changed here.
Regression sources are unrun.

## REST CurrentUser original admission

The ordinary optional auth middleware publishes a private request-local
user admission alongside its existing AuthContext, principal and RBAC
marker. CurrentUser and OptionalCurrentUser reuse that original snapshot
rather than load a replacement grant/user view. They bind the authorization
header digest, tenant context (including intentionally tenantless operator
admission), exact RBAC marker and current task-local validity. At extraction
they recheck database clock, local signing authority and existing durable
credential/static/module authority, without expanding the original ceiling.
Removed or substituted credentials, a lost marker, and revoked authority fail
closed; ordinary anonymous admission cannot be upgraded by later headers.
Independent standalone extractors without middleware markers and protocol-owned
OAuth/MCP endpoints retain their prior contract. User profile fields remain
the admitted snapshot, not an always-current profile read. The check is an
observation, not a transaction fence. Focused regression sources are unrun.

## HTTP GraphQL original admission binding

The optional auth middleware publishes an internal marker containing the
same credential-bearing RBAC snapshot it installs task-locally. HTTP GraphQL
uses the admitted AuthContext, principal kind and marker, rather than
re-resolving the bearer and constructing a replacement scope. It requires
the exact original permission snapshot and valid matching task-local state
before expanding GraphQL permission implications; tenant mismatch and missing
or partial admission fail closed. Authenticated execution retains the original
scope state (including terminal invalidation); anonymous execution explicitly
masks any outer scope. Standalone authenticated GraphQL HTTP callers must
install the canonical middleware, not just inject public context extensions.
WebSocket revalidation and independent REST CurrentUser extraction are unchanged.
Existing durable root admission remains in force; this is not a transaction
fence. Focused regression sources are unrun.

## Modules GraphQL document and resolver authorization

The native dependency-preview resolver and install/uninstall mutation use the
same full target membership guard as additive presets. Unsupported membership
changes are reported through the existing blocked reason and typed validation
error; they never fall back to active-snapshot replacement. Unrelated retained
modules are not treated as additions. The generic manifest/build replacement
adapter only accepts unchanged membership; operator commands require an
existing verified serving composition. These are admission boundaries, not
proof of physical installation or rollout.

The selected document's protected Modules root fields (including aliases and
fragments) are checked against the caller's admitted read/manage permission
before any resolver runs. Recovery settings/data, exact settings reads,
reviewed settings CAS, transition and retention operations participate in
the same base classification. The resolver independently intersects the
admitted credential-limited permission set with durable/scoped RBAC, checks
the exact active tenant, and never widens the credential by a later grant.
Native and GraphQL exact static settings reads share the same request ceiling.
GraphQL module settings updates and both documents in reviewed CAS use
`rustok_settings::parse_settings_json` before owner normalization and receipt
admission. Out-of-range integer literals fail as bad input without exposing
the submitted document. The receipt hash format is unchanged. An integral
float that would change value on JSON readback uses the exact integer spelling.
Platform operators, direct-session operations and transaction-bound owner
checks still require their stronger authority. The reviewed settings CAS
invalidates the local effective policy cache after success, including replay;
durable events and generation fences remain the cross-process contract.
Public and authenticated shell availability projections are not module
inventory permission gates. Pre-execution classification is not a guarantee
that an entire mutation document is transactionally atomic.

## Canonical network identity and forwarded authority

IPv4-mapped IPv6 peer and forwarding hop addresses normalize to IPv4 before
proxy trust decisions and client identity construction. Explicit mapped
IPv4 CIDRs (prefix at least 96 within the mapped range) retain equivalent
IPv4 trust; broad native IPv6 CIDRs do not grant IPv4 trust. Native IPv6
remains unchanged. HTTP and deferred WebSocket share the canonical IP key.
Direct and trusted forwarded hosts use the same authority syntax validation,
including numeric in-range ports and rejection of userinfo. Malformed
forwarded host values do not fall through to another host source. Existing
nearest-proxy append/overwrite requirements and header precedence remain.
Previously separate mapped-IPv6 Redis counters expire naturally; they are
not merged into IPv4 counters. All replicas must cut over consistently.
Focused regression sources are unrun.

## Credential transport rate-limit parity

Native Auth credential functions (sign-in/up/out, refresh-token, accept-invite
and forgot-password) use the existing Auth IP-only namespace before the
native dispatcher. REST session management, including the dynamic
single-session revocation and revoke-all paths, uses that namespace as well;
the path-family rule also includes session listing. Native current-user and
unrelated API paths retain the general API quota. This protects the browser
peer before the native HTTP relay can replace it with a server peer. The
upstream REST request still independently spends its normal budget using
its own trusted network identity; no forwarded identity or quota bypass is
introduced. A co-located relay may therefore consume the same IP budget
twice if both requests resolve to the same IP, and shared server peers can
remain a separate bottleneck. Independent standalone UI hosts require their
own admission. Focused composed-policy regression source is unrun.

## Mandatory IP rate-limit budget

Both HTTP rate-limit middleware entrypoints charge the selected namespace's
canonical IP counter before checking any optional bearer-derived scope.
A signed tenant/app claim may add a narrower counter but cannot substitute
for or expand the IP quota. Auth remains IP-only; the existing API and
OAuth namespaces and key spellings are retained. The API IP bucket is
shared with deferred GraphQL WebSocket operation starts. Invalid/missing
bearers do not create an extra scope; disabled limits do not charge.
The host charges the IP attempt first and never refunds it if the later
scope is denied, unavailable or cancelled. Redis charges are separate atomic
commands; no multi-key transaction or exactly-once debit is promised.
Success headers report the smaller remaining budget and conservative
longer reset. This intentionally reduces aggregate capacity for callers
sharing an IP, and may add a second counter/backend operation per authenticated
HTTP attempt. Mixed-version replicas do not enforce the same rule until
cutover; existing scoped Redis counters remain valid but past scoped
charges are not retroactively included in the IP counter. See
[Request trust ADR](../../../DECISIONS/2026-04-03-request-trust-and-tenant-hardening.md).
Regression sources are unrun.

## Redis rate-limit counter creation and readiness

A missing counter is created with SET NX PX in one command, avoiding an
persistent orphan if setting a TTL fails after a write. Existing positive
counters retain their expiry; persistent legacy keys still receive the
configured expiry before GET/INCR. TTL above the configured window denies
admission before charging, and the host independently checks returned TTL.
The Redis fixed-window counter is now owned by `rustok-cache` and composed
through `CacheService::redis_fixed_window_counter`. The host retains quota
policy, local non-evicting counters and transport-specific error mapping.
The Redis counter never falls back to a local quota on timeout or failure.

Deployment-selected value caches now retain runtime-managed backend handles.
The terminal value-cache admission fence closes after worker and event drains
have been attempted; a cache service initialized after shutdown starts is born
with that admission closed. After retirement the host waits for admitted
value-backend I/O and construction within the shutdown timeout, recording
incomplete drain evidence on failure. This does not retire distributed counters,
leases, or the invalidation bus and is not an administrative mode change.
Redis readiness and runtime metrics now exercise the admission script
twice on a unique hashed probe identity with a five-second expiry, checking
creation, increment and nonextended TTL rather than PING. No DEL or CONFIG
permission is added; deployments with restricted Redis ACLs must permit
SET as well as the existing script, PTTL, GET, INCR and PEXPIRE commands.
Probe keys expire even when the host cancels after creation.
This detects some incompatible window settings but not every shorter TTL,
counter deletion, eviction, or rollback after failover. Redis key format,
request quotas and existing counter representation are unchanged.
Focused regression sources are unrun.

## Non-evicting memory rate-limit authority

The process-local memory limiter retains active fixed-window counters in a
bounded map with an ordered expiry queue, not an eviction cache. One short
async-mutex critical section reclaims expired windows and charges/adopts a
fixed-size SHA-256 identity key. At the existing 100,000-key per-namespace
limit, unseen identities receive backend-unavailable (HTTP 503, WebSocket
1011); tracked identities retain their exact quotas until the original
window expires. Expiration runs on admission and maintenance, and stats
exclude expired windows. Clones share the same state. This deliberately
trades admission of new identities under saturation for preservation of
existing limits. Memory state is not distributed or restart-durable.
Redis retains its atomic counter script; distributed deployments must
prevent early key eviction (prefer a dedicated Redis with noeviction and
adequate memory). The active health probe described below tests counter
writes, not retention or failover durability.
See [ADR](../../../DECISIONS/2026-12-01-rate-limit-counter-retention.md).
Focused regression sources are unrun.

## GraphQL WebSocket operation rate limiting

The upgrade retains its existing shared Auth IP-only quota. Before a
`start` or `subscribe` message enters the protocol queue, the inbound
forwarder charges the runtime's shared API limiter using the same canonical
IP-only key as HTTP. A reconnect, tenant/channel selector or operation ID
does not reset that counter. Every HTTP request in the same API namespace
now spends that IP bucket, including requests with verified bearer dimensions.
WebSocket operation admission remains IP-only. Disabled rate
limiting stays disabled; missing API limiter with enabled policy rejects
upgrade. Exceeded quota closes with 4429 and backend failure with 1011;
neither reaches the engine. Stop/complete and ping/pong do not spend this
operation-start quota. This is operation admission, not a subscription
event/output quota or distributed authorization fence. Memory storage is
process-local and Redis remains the configured cross-replica backend.
Focused regression sources are unrun.

## Durable GraphQL WebSocket channel snapshot

Connection initialization resolves Channel directly through its owner between
two reads of the durable resolution invalidation generation, never attaching
a fresh generation to a TTL-cached result. The authenticated connection lease
publishes the generation together with auth evidence, including unresolved
channel context. The existing pre-poll, periodic and post-output auth
revalidation checkpoints also read the Channel generation, bounded by two
seconds and credential lifetime. Drift, missing generation or read failure
closes the connection through the existing authorization-changed path;
reconnect is required. The global owner generation conservatively invalidates
unrelated connections too. This is snapshot revocation at transport
checkpoints, not a transaction fence for every resolver/effect or a guarantee
that a write already admitted cannot commit. Existing artifact SQL fences
and selector precedence remain unchanged. OAuth association is not newly
interpreted as a global deny rule. Focused regression sources are unrun.

## Channel resolution in-flight invalidation fence

HTTP and deferred GraphQL WebSocket resolution recheck the runtime-local
tenant cache version after every awaited lookup, including negative results
and direct owner resolution. If the version changes, or a cache-backed lookup
loses its healthy invalidation listener, the result is discarded and retried.
Three unsuccessful stabilization attempts return 503 rather than publish an
obsolete context. This fences invalidations observed locally during resolution;
it is not a transaction-bound authorization fence or protection from a
durable generation change not yet observed by this replica. The existing
owner policy order, valid-but-unmatched fallback, and artifact transaction
generation authority remain unchanged. Explicit query channel values now
require valid percent escapes and UTF-8; unrelated query parameters and
well-formed form decoding retain their existing contract. Regression sources
cover in-flight invalidation, bounded failure and malformed selectors; unrun.

## Request authority and tenant transport parity

The canonical HTTP edge validates direct request authority before CORS or
tenant/channel/auth resolution. A request-target authority (including HTTP/2
`:authority`) supplies Host when no Host field exists; conflicting direct
authorities (case-insensitive exact authority spelling, including port),
duplicate Host fields and malformed explicit Host values fail with a fixed
400 error. Forwarded-header trust still follows the configured proxy policy.
The normalized header snapshot is also consumed by WebSocket channel resolution.
Blank explicit tenant headers fail instead of selecting another header or
the development default. GraphQL WebSocket SingleTenant initialization
loads only the configured default UUID and correlates the supplied slug as
an assertion; multi-tenant self-resolving handshake behavior is unchanged.
The shared HTTP/WebSocket resolver reuses positive or negative tenant cache
entries only in a trusted generation with healthy invalidation. In known
startup, shutdown or degraded states it reads the Tenant port directly,
without a cache hit or fill. This does not remove the asynchronous delivery
window while invalidation is healthy. Focused regression sources are unrun.

## Late worker readiness observation

The HTTP readiness collector completes bounded dependency and module I/O
before sampling the required worker inventory and cache-reconciliation
supervisors. It then samples bootstrap, JWT lease and shutdown admission
before aggregation, preserving existing host-mode and criticality rules.
The result is a late local observation, not a simultaneous snapshot of all
tasks. A regression terminates a required worker during dependency I/O and
asserts critical failure in the resulting readiness response. Source test
authored, not run. See [health.md](./health.md#runtime-worker-checks).

## Host capability composition and transport isolation

The host finalizes deployment-selected providers and the module extension
registry before publishing one `SharedHostRuntimeContext` for the runtime
generation. Commerce, Media, Storage, Alloy, Profiles and marketplace
capabilities are composed into that immutable snapshot once. Module-work
registration, GraphQL and native server functions consume clones of the same
snapshot; no consumer rebuilds provider registries or replaces extension
identities.

GraphQL schema composition is now a consumer only. It requires the
boot-published host context, `SharedFieldDefinitionCache` and `StopHandle`,
and does not construct Commerce/Media providers or start reconciliation
workers. Serving-only runtime services (Flex invalidation/generation and
SEO redirect reconciliation) are initialized explicitly by host bootstrap
before the schema is published.

`worker` hosts still receive the common capability snapshot for background
module work, but do not compose an unserved GraphQL schema or start
GraphQL-owned cache workers. `registry_only` hosts do not compose the
capability snapshot or GraphQL runtime. The shared worker inventory,
readiness and runtime guardrails classify Flex/SEO cache tasks as required
only for HTTP-serving profiles. Source regressions authored, not run.

### Optional Pricing Index sweep (M8)

Only a background-capable server built with Pricing can register the sweep.
`RUSTOK_PRICE_INDEX_SWEEP_TENANTS_JSON` is a JSON array of tenant UUIDs
(maximum 256); unset or `[]` leaves it off. An opted-in tenant also needs an
installed Pricing sweep configuration with its exact Channel/currency set,
the destination Index storage identity, and a due timestamp. Nothing here
provisions the configuration or switches a storefront route.

Before each PostgreSQL queue claim, the worker intersects the deployment list
with the Tenant owner's current active IDs. An already paused tenant is skipped
without touching its cursor, lease or retry time. Once resumed it is eligible
again without restarting the host. This selection does not replace the live
Auth and module-policy checks after claim, or cancel work previously admitted.

Use the existing `RUSTOK_WORKER_SERVICE_TOKENS_JSON` reference for the consumer
`pricing_index_sweep`. The canonical worker Auth provider resolves a current
tenant OAuth service credential for every page. The worker requires effective
`products:read` and `modules:manage` and enabled Product, Pricing, and Index before
delegating its narrow internal reads. It uses the selected Product owner,
never an embedded fallback for a remote selection. Missing credentials,
revocation, or an inactive module leave the work pending with backoff.

## Single-generation runtime bootstrap

Each ServerRuntimeContext admits at most one context initialization and one
application bootstrap (standalone runtime or complete router). Both application
entrypoints serialize with context initialization and shutdown using the
existing bootstrap lock. The router calls the internal runtime operation
under its own phase claim rather than recursively acquiring that lock.
Repeated calls fail before service publication; errors and cancellation
after a phase claim permanently fail the bootstrap generation. A fresh
context is required for another attempt. Dropping an unsuccessful claimed
phase synchronously closes worker admission and schedules the existing
runtime-owned ordered drain on the current Tokio runtime. Direct callers
must still await shutdown to observe its outcome; without a live Tokio
runtime they must initiate the drain themselves. The executable also awaits
that same drain and preserves the original startup error. Rejected inputs
before a phase claim and successful phases do not request shutdown.
Partial publication is not rolled back; durable side effects
retain owner recovery rules. Readiness reports an observed incomplete or
failed bootstrap as critical. Contexts constructed by lower-level callers
without a bootstrap claim retain their existing readiness contract.

The runtime-owned Build Control and Marketplace adapters retain only their
actual dependencies (database, selected catalog providers and module registry
as applicable), not a strong reference back to their owning runtime. This
removes two reference-counting cycles without changing domain ownership or
provider selection. Marketplace fallback lookup atomically reuses the runtime
catalog; bootstrap configures the provider chain before publishing the adapter.
The focused ownership and concurrent lookup regressions have not been run.

The RBAC module-availability adapter likewise retains the composed module
registry, permission ownership, database and shared revision-bound policy
cache rather than its parent server context. Tenant availability is still
resolved per call; missing ownership for a composed registry denies all
permissions, and policy resolution failure keeps known module permissions
dormant. A failed immutable ownership catalog requires a fresh composition.
The focused ownership and fail-closed regressions are authored but unrun.
The Forum notification-recipient adapter uses the same composed registry,
permission ownership and revision-bound policy cache without owning the
server context. It requires ownership resolution at composition and does
not treat a missing registry as unrestricted recipient permissions.
Auth lifecycle and administrative adapters published by host composition
hold a non-owning link to the same runtime generation. Operations requiring
runtime services resolve one strong reference before work starts and retain
it through settlement and post-commit email dispatch. An expired runtime is
an error, never a new service registry. Standalone adapter constructors
retain their existing ownership contract. Ownership regressions are unrun.
The Events delivery graph also uses non-owning links for its runtime-owned
cache generation gate and Iggy delivery decorators; notification intake
captures only the database. An admitted root or contract delivery retains
its runtime generation while in flight; an expired owner fails closed.
The standalone gate constructor still owns its supplied runtime.
The static module registry reader retains the database and compiled module
registry, not the owning server context. GraphQL and native Admin reuse one
published reader. It reads lifecycle state and package metadata from the
active local composition; it does not fetch external catalogs or read
marketplace publication tables.
GraphQL schema composition uses a dedicated per-runtime lock, rechecks the
published schema after admission, and publishes only a successful build.
Concurrent callers share the same schema identity; composition does not hold
the typed registry write lock. Focused concurrency regressions are unrun.

Manifest validation runs before configuring Product and Profile Media
deployment providers, publishing application service identities, or opening
storage. Standalone runtime and full router bootstrap execute the same
deployment selection; an invalid remote configuration cannot silently fall
back to embedded execution through the standalone entrypoint. The Profiles
public-image port is selected while building the single extension registry,
before capability factories, event listeners, module work and GraphQL or
native API consumers capture it. Host bootstrap then publishes one
`SharedHostRuntimeContext`; module work, GraphQL and native server functions
consume the same provider snapshot without rebuilding or replacing it. The context owns the effective settings Arc; the
legacy explicit router settings argument is only a consistency assertion
and conflicting input is rejected before top-level bootstrap claims a phase.
Router composition rejects authentication context and rate-limit trust
policy mismatches. The raw host document (including CORS and native
adapter settings) is bound once per runtime and cannot be replaced by a
later router call; the executable binds its original document before
startup. CORS environment precedence is unchanged. The typed shared
settings wrapper uses the same Arc as context extractors, not a copied
configuration. Existing per-worker safe retry policies are unchanged.
See the [bootstrap ADR](../../../DECISIONS/2026-12-01-runtime-bootstrap-single-generation.md).
Focused regression sources are unrun.

## Managed HTTP transport

The executable owns TCP connection tasks and Hyper HTTP/2 executor tasks in
JoinSets, preserving the composed Axum router and trusted socket ConnectInfo.
A socket permit is acquired before accept and retained by the IO object,
including HTTP/1 upgrades. The first-request deadline covers protocol
detection and the first complete request. After expiry the host does not poll
Hyper for another first request, even if the socket woke the task before the
timer. Requests already dispatched are not dropped by this first-request
deadline. Hyper's HTTP/1 header timer still covers subsequent requests.
Transport shutdown stops accepting and closes the listener. Connections
that have not dispatched a first request are closed without waiting for
protocol negotiation. Connections that have already dispatched work receive
graceful shutdown, with one configured drain budget shared by connections and
Hyper executor tasks.
The serving future continuously reaps both task sets, including when no new
stream is submitted. A socket accept error delays only the next accept attempt
by 250 ms; shutdown and task completions remain observable during that delay.
An unexpected task panic or cancellation stops
transport admission and triggers the same ordered drain; ordinary peer
protocol/IO errors remain connection-local. After connections finish,
executor admission closes atomically and residual tasks receive the
remaining grace. Only expiry forces abort, followed by a separate
two-second bounded join. The first transport failure is preserved even if
cleanup also fails; task failure or deadline expiry is not clean shutdown. GraphQL and build-stream upgrades retain
their separate WebSocket shutdown contract. See the [transport ADR](../../../DECISIONS/2026-12-01-managed-http-transport.md)
and [configuration reference](../../../docs/operations/configuration-reference.md#2-server--network-configuration).
HTTP/2 extended CONNECT negotiation matches Axum's transport setting; the
application's existing route methods and authorization are unchanged.
Network regression sources cover graceful HTTP/1 completion, HTTP/1 and
HTTP/2 task panic, forced HTTP/2 stream cancellation, residual executor
completion/timeout, socket admission and incomplete first requests.
This is not an absolute process-exit deadline, a per-HTTP/2-stream header
timer, or a durable mutation cancellation guarantee. Tests are unrun.

## HTTP drain ownership and streaming backpressure

Fatal JWT supervision now signals the same HTTP shutdown path and awaits
Axum's connection drain before worker teardown; a secondary drain failure
does not replace the original supervisor error. The OS signal and supervisor
remain independently polled during normal serving and graceful drain.
Failure to register or receive the required OS shutdown signals is fatal,
not an ordinary successful stop. Unix installs both SIGINT and SIGTERM
handlers before asynchronous startup advances. A signal-handling failure
during migration waits for the migration to finish; during serving it
closes admission and drains HTTP before worker teardown. The initial
failure remains the returned error even if drain also fails. Regression
sources for signal failure and ordinary signal completion are unrun.
The router-wide semaphore is acquired inside the request deadline and
retained through response body completion, error or drop, including streaming
responses. Body frames, trailers and size hints remain unchanged; this is
a response-production quota, not a guarantee of TCP flush or a socket cap.
WebSocket upgrades continue to use their separate lifecycle reservations.
The managed transport now owns connection tasks and bounds their drain as
described above. The previous streaming regression sources remain unrun.

## HTTP and GraphQL WebSocket shutdown

Axum graceful shutdown publishes a separate runtime-local HTTP shutdown
signal. Readiness fails and new GraphQL and build-stream WebSocket upgrades
are rejected with HTTP 503. Ordinary accepted HTTP requests retain access
to the live worker runtime.
Both upgrade handlers reserve a read guard before the response; completion,
cancellation or failed upgrade releases it. Shutdown interrupts pending
protocol work, including build-stream authorization revalidation and event
delivery, and attempts a bounded 1001 close. The GraphQL inbound forwarder is
aborted when the protocol task exits, with up to two seconds to reap it;
connection cancellation also requests abort. During shutdown the close frame
and inbound join run concurrently. An incomplete inbound join is recorded as
a shutdown failure even if the connection reservation was released. A missed
close frame on a disconnected peer alone is not a shutdown failure. Build-stream
shutdown, post-stop admission and bounded cleanup regression sources are unrun.

Before draining producer handles, runtime shutdown closes upgrade admission
and waits up to six seconds for reserved connections. Timeout is diagnosed
and worker drain continues. Interrupted GraphQL mutations retain the same
durable recovery obligations as peer disconnect. No exactly-once guarantee
is introduced; ordinary HTTP shutdown is bounded by the managed transport.
Focused admission, readiness and cancellation regressions are unrun.

## Runtime shutdown completion evidence

The ordered runtime drain returns an error when a startup publication
barrier or WebSocket drain expires, a cooperative worker fails or requires
forced abort, or accepted installer/email work cannot finish within grace.
Deliberately cancelled read-only listeners are successful only if their
cancellation joins within the bound. A runtime-local failure set survives
repeated drains, including abnormal termination of the owned drain task; an
empty registry cannot prove that discarded work completed. Cancelling only a
caller awaiting shutdown is not a drain failure. Downstream stages still run
after reported bounded worker failures, including dispatcher and forwarder,
and the executable returns
the original host failure when one already exists. This is process-local
completion evidence, not a proof of durable business success or a hard
process-exit bound. Regression sources are unrun.

An enabled Comments TCP listener is required on its serving host, including
API-only and SSR profiles that do not run the general worker set. The optional
schedule audit handoff remains a background-host responsibility. Startup records
each requirement after validating the profile, separately from the task handle:
a missing or stopped elected task fails readiness and is reflected in the shared
worker metrics. Disabled operations remain non-critical. The regressions model
host profiles and task states without starting a TCP service.

Paid-order label recovery and marketplace financial recovery are required only
after their starters resolve the Fulfillment registry or Marketplace Financial
runtime, respectively. Compiling the features alone does not make these workers
mandatory. Once elected, their requirements survive removal of their handles.

## Comments TCP listener lifecycle

The host-owned Comments TCP listener is opt-in and binds only to an explicit
loopback address. It uses the Comments owner port with bounded frame reads
and connection concurrency. A serving host that enables the listener also
tracks it as a required readiness worker.

Shutdown stops admitting new connections before draining accepted ones. If the
configured drain grace expires, the listener requests cancellation and gives
connection tasks a separate two-second join grace. A forced cancellation is
recorded as incomplete shutdown even when the join succeeds. These source-level
checks do not establish TCP runtime or production verification.

## Concurrent runtime shutdown ownership

The runtime owns the ordered shutdown task and its JoinHandle, independently
of the bounded bootstrap-publication barrier. A dedicated async mutex serializes
joining or replacing that handle. Callers await it by mutable reference; a
cancelled waiter leaves the registered task running, including its current
producer joins. The task proceeds through producers, dispatcher and event
forwarder even with no waiter. A subsequent call rejoins it, rather than
snapshotting a partially drained runtime. After a clean drain, later calls do
not restart shutdown or re-enter startup barriers. A failed drain may still
be retried to take remaining registered handles, without erasing its failure
evidence. Existing per-worker deadlines and abort-on-drop guards remain in
force. The installer task registry also serializes its own drain callers.
Cancellation before drain ownership is acquired is harmless; cancellation of
an actual installer drain aborts its local JoinSet and records a sticky
failure, so a later empty drain cannot report clean shutdown. This is process-local ordering, not a crash guarantee or protection
against runtime destruction.

Regressions hold the bootstrap lock across concurrent shutdown attempts and
after a successful drain, cancel waiters during accepted installer work, and
distinguish actual drain task cancellation from waiter cancellation. Rust tests
were not executed in this environment.

## Host startup preflight and cancellation

The executable resolves and validates its configured binding and port before
opening databases, applying migrations or admitting JWT generations. Actual
socket binding still happens after runtime bootstrap. YAML parse failures
report the configuration path and available line/column, without displaying
parser text that could quote secret values.

The shutdown signal also interrupts pending JWT document preparation and the
initial lease renewal before the HTTP runtime is published. Dropping the
unpublished supervisor revokes local authority; a durable grant already
committed retains its conservative lease horizon. Migrations continue to use
the existing finish-before-exit rule.

The focused configuration redaction regression is unrun; compilation and
runtime verification remain with the maintainer.

## Production and platform settings validation hardening (2026-11-28)

Production database validation now requires an explicit URL-authority host; a
query-only `host` parameter cannot substitute for it. Authority hosts and
query overrides are checked for loopback, socket and placeholder targets.
These targets are rejected independently of the database name, including
when only a query override points to a prohibited endpoint. IPv4-mapped IPv6
addresses are classified by their canonical IPv4 identity, consistently with
request trust. Non-production endpoint policy is unchanged. Regression sources
added; tests remain unrun.

SuperAdmin bootstrap, installer configuration, runtime host mode, event
delivery profile and Alloy sandbox endpoint handling now fail closed on
non-Unicode environment values. Missing optional values retain their existing
fallback behavior.

Platform settings validation now accepts only implemented email providers
(`smtp` and `none`), rejects credentials/query/fragment components in
`general.site_url`, and validates OAuth provider-array identifiers and
credential field types.

Focused regression tests were added for these cases. Compilation and tests
were not run in this session; maintainer verification remains pending.

## GraphQL resolver telemetry

Resolver debug events use the validated schema field name (`ResolveInfo::name`),
not the response path or client-defined alias. This keeps field identity stable
across aliased and indexed results without changing GraphQL response keys.
The focused source regression covers both path forms; it has not been executed.

## Registry direct-session admission (2026-11-25)

Registry V2 controller and publication/artifact/owner-transfer middleware now
share the canonical direct-session grant classifier. Invalid identities,
ambiguous grant facts and OAuth delegated/service grants cannot construct
request authority through these entry points. Direct sessions continue to use
request-effective permissions; runner credentials and public catalog reads
remain separate. Persisted principal JSON is validated against the canonical
structured shape; malformed or legacy string payloads fail the marketplace
projection instead of being rewritten to a synthetic `legacy:unknown` label.
Registry authority cannot be built through unchecked public constructors.
Owner-transfer requests reject nil target identities before dry-run or mutation.

## Default SuperAdmin bootstrap identity and conflict recovery (2026-11-25)

The configured email is normalized by the Auth owner before tenant provisioning
and account lookup. The configured tenant slug is validated and canonicalized
before the first lookup and reused on the same Tenant owner read path on
retry; changes in whitespace or case do not change the selected identity.
A typed duplicate-email creation result is reconciled
only by reading the exact tenant/email identity outside the failed creation
transaction. Existing users retain their role, status, password and profile;
other creation errors and conflicts without a matching identity remain errors.
This is idempotent bootstrap, not account recovery or privilege elevation. A
new operator-provisioned SuperAdmin is marked email-verified in the same
creation transaction because the configured mailbox is an explicit operator
attestation; this prevents `email_verification` from stranding the first admin.
An existing account is never rewritten or silently verified on restart. If an
existing SuperAdmin is still unverified while email verification is enabled,
bootstrap emits a warning and leaves recovery to the normal verification or
explicit account-recovery path.

## External Iggy configuration validation parity (2026-11-25)

External Iggy settings save, readiness and startup share connector-owned
connection-string validation, including the resolved password, TCP protocol
and inherited TLS parameters. Deployment and stored address lists are
normalized before use, preserving first occurrence and endpoint priority.
Validation is structural and does not prove broker reachability or
authentication. Bundled mode validation is unchanged.

## Worker group cancellation ordering (2026-11-25)

When a runtime worker group exhausts its cooperative shutdown deadline, the
host aborts every remaining group member before awaiting any individual
cleanup. Group members then share a separate one-second abort-join grace;
single runtime/module workers use the same bounded grace. Installer job tasks
retain their separately configured abort-join grace. A handle still unresponsive
after its grace is released so the shutdown helper does not await it indefinitely.
Cancellation of the owned drain task still aborts its owned handles; cancellation
of a waiter does not cancel that task. The runtime-wide
StopHandle uses the atomic shared singleton primitive, with no unregistered
fallback handle. Producer/dispatcher/forwarder shutdown order is unchanged.
Abort remains cooperative at Tokio cancellation points, so cleanup of a
non-yielding task is not guaranteed.

The durable worker admission helper also treats a closed shutdown watch as a
terminal signal even if its last value is `false`. The payment provider,
marketplace financial recovery, outbox retention, forum search inbox,
notification intake/candidate/fanout, Social Graph consumer, Product Media
release and paid-order label recovery loops use this check before new work.
The Product Media and paid-order label loops prioritize a ready shutdown
signal over a ready periodic tick. Product Media also rechecks admission
before resolving the catalog runtime snapshot. Already-admitted durable
operations are not cancelled by channel closure. Source regressions were
added but not executed.

## Forwarded authority parsing (2026-11-25)

The shared request-trust boundary preserves quoted RFC Forwarded delimiters,
rejects duplicate parameter names and malformed selected elements, and
distinguishes missing forwarded host from invalid forwarded host. Ambiguous
direct Host fields are rejected consistently for tenant and channel selection.
Proxy CIDR trust, rightmost-hop selection and X-Forwarded-* precedence are
unchanged; the edge must still append or replace untrusted forwarding facts.

## Redis rate-limit recovery and acquisition deadlines (2026-11-25)

The two-second Redis connection acquisition deadline includes time waiting for
the shared initialization slot as well as the connection attempt. Failed or
cancelled initialization leaves the slot retryable; no memory fallback is
introduced. The atomic counter script assigns a recovery TTL to a persistent
key before reading or incrementing it, so wrong-type and overflowing counters
fail closed without blocking that identity indefinitely. Existing positive
TTLs are not extended. Redis command execution retains its separate deadline.

## HTTP observability response integrity (2026-11-25)

Readiness GET responses cannot promote an HTTP failure to success based on
a contradictory JSON status. Unknown or contradictory readiness states
return a generic unhealthy response; public redaction emits a new aggregate
representation without privileged body metadata. HEAD and unsupported methods
retain the router's status. Health and metrics responses carry
`Cache-Control: private, no-store` from the outer HTTP edge, including
short-circuited failures. The observability authentication path classification
is shared between user-auth exclusion, monitoring authentication and edge
cache policy. Host authority and monitoring-token admission remain separate.

## Global event configuration persistence (2026-11-25)

Event-delivery profile and Iggy connector saves use a database-level singleton
upsert, preserving the original creation timestamp and replacing the mutable
configuration and actor together. Concurrent first saves no longer race through
a separate existence check. This retains the existing last-writer-wins policy;
it is not a cross-table compare-and-swap or a live transport reconfiguration.
External Iggy addresses accept bare host:port (including bracketed IPv6) with
a nonzero port, not URL credentials, paths, query strings or fragments. Invalid
address errors omit the submitted value.

### Workflow durable cron admission / outcome review refinement (2026-11-23)

Cron now atomically checks the current firing attempt and locked workflow
definition, then inserts its execution journal in the same transaction before
any external step begins. This closes the operator-requeue race where an older
worker could still insert a journal after a review found none. Long-running
attempts heartbeat only while the same token is current; the engine rechecks
the token before further steps and finalizes its status under a firing-row
write fence so a late worker cannot overwrite operator recovery.

Operator `confirm_external_completed` / `confirm_external_failed` can
resolve the full overall workflow execution outcome only with human
`workflows:manage` authority, bounded evidence and explicit confirmation
that the former worker is stopped. The operator must account for **all**
remaining steps and possible remote side effects, not just one HTTP response.
`confirm_terminal` remains a reconciliation of a previously terminal
journal, while `requeue_confirmed_unstarted` refuses any firing with an
execution journal. All updates and immutable review rows commit together.
This is not provider-level exactly-once. Migrator composition already includes
Workflow-owned migrations through the canonical ModuleMigrationSource.

Source regressions now cover competing claimers, immutable audit, stale token,
unstarted requeue, terminal review, external failure resolution, HTTP
no-blind-retry and schedule revision on step edits. None were run by request.


Local documentation for the main RusToK backend host application. This file captures only the live composition/runtime contract; detailed runbooks, framework notes, and rollout plans live in specialized documents inside this folder and in the central docs.

### Additional 2026-11-23 host cache and readiness hardening

- Pages event deduplication follows the generation-store owner identity,
  rather than a process-global event-ID set or value-backend instance.
  Independent `CacheService` owners within one process each rotate their own
  generations; ports sharing the same owner suppress duplicate rotations.
  Invalidation does not initialize the cache value backend. The weak registry
  is bounded and does not retain retired cache hosts.
- The `/health/ready` aggregate now samples the shared shutdown signal
  after asynchronous dependency checks in **every** host mode, including
  registry-only and surface hosts. A stopping process responds 503 even if
  its dependencies remain healthy and it has no required workers.
- Readiness circuit breakers are held in the `ServerRuntimeContext` rather
  than keyed globally across all hosts in the process. A dependency failure
  in one runtime no longer prevents another runtime from testing its own
  healthy dependency. Clones of the same runtime still share the breaker.
  Each check name serializes admission, I/O and observation with a
  cancellation-safe async lock; overlapping callers can reuse the same
  observation. Failed half-open recovery immediately reopens the breaker
  instead of resetting the failure streak. See [health.md](./health.md#dependency-circuit-recovery).
  Source regressions authored, not run.
- HTTP readiness and GraphQL `systemHealth` use one shared storage-probe service.
  Its non-nil object identity and operation lock are scoped to the
  `ServerRuntimeContext`, so concurrent probes cannot overwrite or delete
  each other's staging object. After admission, a bounded task keeps the lock
  through the write, read-back and cleanup even if its HTTP/GraphQL waiter
  is cancelled. The write and exact read-back of a fresh payload share a
  two-second deadline. Cleanup has its own two-second budget after either
  success or failure, and later probes reuse the same key. Shutdown closes
  admission and waits up to five seconds for an admitted probe. This does not
  guarantee cleanup after process death or a delayed backend commit. Both health
  transports resolve storage from
  the live runtime and use the same probe result and metric update. In the
  media-enabled profile, missing storage is degraded, never healthy; an
  unhealthy database still takes precedence in the GraphQL aggregate.
  A GraphQL regression covers missing storage and later runtime registration
  against the same schema; it has not been executed.
- Server build code generation watches optional module manifests and both
  fallback GraphQL entrypoint paths even before those files exist, so adding
  a package manifest or GraphQL entrypoint cannot leave generated wiring stale
  until a clean build.
- The in-process artifact executor fingerprints the running server binary on
  Tokio's blocking pool; hashing a large executable no longer occupies an async
  worker thread during runtime composition.
- The release image sets the production environment, config directory and
  HTTPS/HSTS declaration explicitly. It contains only the server binary and an
  empty operator-mounted `/app/config`; development/test/browser-smoke YAML is
  never copied into the production image. The Linux release archive carries
  only `production.yaml.example` plus setup instructions.
- RBAC invalidation publishers receive the `CacheService` owned by the same
  `ServerRuntimeContext` as the listener. Independent runtimes cannot redirect
  user or namespace-wide invalidations through another runtime's local bus or
  Redis client via a process-global publisher pointer.

## Purpose

## Server audit continuation — Workflow-owned durable cron recovery (2026-11-23)

The server only composes the Workflow owner's `start_with_stop` scheduler
after `validate_persistence` confirms the additive owner cron tables exist.
Workflow owns bounded schedule backfill, cursor/queue CAS, per-firing execution
idempotency, stale attempt quarantine and permissioned operator reconciliation.
A missing migration fails host initialization instead of leaving an apparently
running cron scheduler. Host stop still joins accepted executions with its
existing force-abort fallback. The proposed Workflow ADR, migration and
source regressions require maintainer review and execution; no runtime proof
or exactly-once external effect guarantee is claimed.

## Server audit continuation — Workflow cron execution supervision (2026-11-23)

The previous Workflow cron scheduler detached each execution task with
`tokio::spawn`; stopping its scheduler task did not account for accepted
executions. Workflow now owns the spawned tasks in a `JoinSet` and provides
`start_with_stop`. The server passes its existing host stop receiver directly
to the Workflow owner. That owner refuses new firings after stop, also checks
between database/step-load awaits, and drains already admitted executions
before its scheduler JoinHandle completes. The host's five-second forced
abort remains the outer bound; this does **not** provide distributed cron
claims, missed-firing recovery or crash-safe execution replay. Two owner
regressions were authored for accepted-task drain and pre-signaled stop.
All checks remain unrun at the maintainer's request.

## Server audit continuation — producer/dispatcher shutdown ordering (2026-11-23)

The host previously joined Outbox relay shutdown concurrently with module event
dispatcher shutdown. The dispatcher could unsubscribe while the relay was
finishing a committed Outbox delivery and waiting for the local listener
acknowledgement. Shutdown now joins all upstream producers (including the
cooperatively draining relay) first, then requests the dispatcher stop, and
finally drains the event forwarder. This keeps the required listener registry
available for accepted relay work and the forwarder available for event writes
from a finishing dispatcher handler. A focused test holds an in-flight relay
drain and asserts that the dispatcher remains registered until it completes.

Each stage still has the existing bounded shutdown/abort fallback. Process
loss, a deadline exceeded by an external provider, and a rejected local
consumer remain recoverable owner-side delivery outcomes, not exactly-once
guarantees. Regression code is authored, not compiled or executed.

## Server audit continuation — cooperative Outbox relay drain (2026-11-23)

The Outbox relay supervisor previously aborted its inner `JoinSet` on every
graceful stop. A pass can have dispatched an event to an external transport
and still be awaiting its durable status acknowledgement, so aborting the
future at that point manufactures an ambiguous result and unnecessary replay.
The supervisor now owns each pass directly, checking the shared terminal
watch helper before admission and during the retry wait. Explicit stop and
sender closure both fence the next pass. It finishes an admitted
`OutboxRelayPort::process_pending_once` pass without racing it against stop.
Unexpected pass panics restart after the existing five-second backoff while
admission remains open. If stop prevents restart, the original unwind reaches
the host's JoinHandle instead of being logged and converted to clean shutdown.
Forced abort drops the pass with its owner, without a second spawned poller.
A regression constructs a real SQLite Outbox row and a blocking
transport, requests stop during publication, and verifies that the row is
acknowledged `dispatched` after the transport completes. Additional source
regressions reject a closed watch before the first poll and require a panic
during an admitted pass to be visible to the joiner.

This is graceful process-local shutdown, not exactly-once external delivery:
the host's five-second forced-abort deadline, broker ambiguity, crash/restart,
and lease expiry still require owner-side fencing and idempotent consumers.
Test code was authored but not run; no compilation or formatting was run.

## Server audit continuation — durable worker shutdown and dispatcher recovery retry (2026-11-23)

The Product Media release loop previously raced its owner batch against a stop
notification using `tokio::select!`. A graceful stop could cancel the batch
after an external Media release but before the owner confirmed absence and
acknowledged its committed queue row. It now checks stop before admitting a
batch and awaits the already admitted batch to completion. Paid-order label
recovery also rechecks stop after waking on its ticker, before starting an
external provider sweep. Both use one server-local admission helper that never
cancels an operation after it starts. Source regressions cover stop-before-start
and stop-during-operation behavior.

Repeated module dispatcher bootstrap used to return immediately when the
required dispatcher was already healthy, so independently reserved optional
Product Media, paid-order label, financial or payment recovery workers could
never be retried after an initially absent dependency. The already-live path
now revisits those idempotent child starters. A focused `mod-product` regression
verifies a pre-published healthy dispatcher can register its missing Product
Media release worker and remains shutdown-drainable.

The graceful-stop behavior does not guarantee process-crash completion or
override the host's bounded forced-abort deadline. Replay, ownership,
cross-replica fencing and external side-effect reconciliation remain the
durable operation owner's responsibility. All added tests are source-only
and unrun by request; no compilation, formatting or runtime checks were done.

## Scheduler startup after terminal shutdown (2026-11-25)

Module-work and Workflow cron initialization distinguish a retained task
from an already drained runtime under their respective initialization locks.
A retained task still passes the shared liveness/stop guard; after shutdown
it cannot be reported healthy and its handle remains available to the drain.
When no handle remains, the stopped-host path returns without registering or
starting work. Module-work still records the composition requirement used
by readiness. A queued module-work initializer also observes the stop signal
without waiting for the registration mutex; it cannot overwrite an existing
requirement during cancellation. The existing stop-before-start and restart-after-drain
regressions cover this no-op; the terminated-task regressions also check
that retained handles are not acknowledged after stop. Tests are unexecuted.

## Server audit continuation — locked login credential-oracle closure (2026-11-25)

Login now checks an active lockout before verifying the user's stored password
hash. Unknown-account and locked-account paths run a fixed-cost Argon2 verification
with an internal candidate, so empty or oversized submitted passwords cannot
skip the timing mask. When a known row has a malformed or weaker-than-current
hash, or the submitted value would short-circuit verification, the stored verifier
and dummy verifier run concurrently; sequential padding would make legacy rows
measurably slower than unknown-account lookups. Current-format hashes use their
normal verifier. The dummy hash is prewarmed during server initialization. The
transactional post-verification check applies the same generic
`InvalidCredentials` result if another request activates the lockout after the
initial lookup. This prevents the lockout window from becoming an online
password oracle while preserving atomic failed-attempt accounting. Regression
coverage is authored but unexecuted.

## Server audit continuation — scheduler startup liveness (2026-11-23)

The module-work and Workflow cron scheduler initializers previously treated a stored
`JoinHandle` as healthy on repeat bootstrap even if its task had already
terminated. The module-work initializer now uses the shared worker-liveness
guard to fail closed without deleting the handle needed for shutdown accounting.
The Workflow cron initializer applies the same guard and propagates this startup
failure through application bootstrap instead of returning a false success.
Concurrent healthy initializers still reuse the running handle, and host stop
continues to prevent late task publication under each initialization lock.

Focused source regressions create already-finished tasks for both paths and assert
that repeat initialization returns an error while preserving shutdown ownership.
They have not been executed; Cargo, Rust tests, compilation and formatting are
reserved for maintainer verification. This change does not solve cron execution
deduplication across replicas, missed schedules after process crashes, or detached
execution-task supervision; those require the Workflow owner's durable contract.


RBAC durable-generation bootstrap now treats only the absence of its
own `rbac_invalidation_state` table as a pre-migration condition and
cancels pending watchdog initialization on host stop. Module
transition recovery, artifact/data-object garbage collection, and
artifact admission reverification recheck stop between independent
stages and tenant/candidate iterations; an already-started durable
effect is not interrupted by these new checks.

Module transition and artifact-maintenance supervisors reject closed shutdown
watches before admitting the first or next maintenance pass, prioritizing
shutdown over a ready interval. The Redis status monitor also rejects a
closed watch before invoking its factory or restarting. Social Graph Index
position and poison-receipt observers use the common stop-aware retry wait
and discard samples completed after shutdown; position observation rechecks
admission between connection and snapshot. Already-admitted durable
maintenance operations still finish before the next independent phase.

At graceful exit, the module artifact maintenance worker closes its local
legacy published-key CAS composition and attempts a durable acknowledgement
for the current cutover drain. The owner checks live permits and settled
effects; an acknowledgement failure is logged and leaves the worker pending.
Normal shutdown outside cutover creates no receipt, and abort/crash cannot
synthesize one. Other compositions and external process/provider proof
remain distinct cutover gates.

The module artifact maintenance worker also retains a UUID keyset cursor for
tenant data-object GC across its 60-second passes. A full page advances the
cursor; a short or empty page wraps to the first page. Discovery failures
keep the current cursor; a candidate-page read failure admits no deletes for
that tenant and does not prevent later tenants from receiving a sweep. The cursor is process-local
and resets on restart; durable candidate rows provide restart recovery.
Each tenant sweep checks persisted holds by the namespace of each candidate
in its bounded page. It uses a separate position in its candidate queue, so
retention-held rows do not prevent later candidates from being examined. A
round ends at its original queue tail even if new candidates arrive; after
that, earlier candidates can be reconsidered. The host retains unfinished
positions only for tenants it discovers in the queue.

The same worker carries an installation-ID cursor for admission reverification.
The owner returns the last row examined, including fresh rows, so the 32-candidate
limit and 8,192-row scan budget continue across passes. Per-candidate failures
advance with the page and are retried after wrap; a scan failure preserves the
cursor.

The remote-executor reaper also listens for host stop while a pass is active.
Its per-claim transactions commit independently, so completed requeues remain
durable and cancellation leaves the remaining expired leases discoverable on
the next run instead of holding shutdown until the entire backlog is scanned.


Channel and RBAC cache-invalidation, tenant-cache and tenant-locale
generation, and Redis-status listener starters now cancel pending
**pre-publication** startup work when host shutdown is signaled. This
includes their startup-mutex wait, initial cache/Redis recovery, and
joins of previously aborted workers. A shared stop-watch helper checks
the subscribed state to avoid losing a stop between check and wait;
published task shutdown still uses each listener's own registry gate
and bounded join/abort contract. The server context and application router
bootstrap entrypoints, as well as the direct worker startup entrypoint,
also use this helper when acquiring their initialization mutexes. A queued
startup exits on stop without waiting for the active initializer; admitted
operations and published handles retain their existing shutdown contracts.
Workflow cron also cancels pending startup-mutex acquisition and its read-only
schema validation. Context bootstrap checks stop before returning success.
Application bootstrap selects the Events writer and checks stop before
provisioning the initial tenant and SuperAdmin. A combined Iggy host starts
the WAL publisher before these writes to bind its route. API-only startup
requires the route to be bound already. The Tenant owner publishes tenant
creation in its transaction, and Auth publishes account registration through
the same writer. Consumers start after handler composition. The worker-host
startup path registers an opened WAL publisher under the direct worker
registration gate before awaiting module consumer cursor admission. A
cancelled consumer startup therefore cannot detach a running publisher.
If cursor startup fails after this new publisher was registered, close
admission and retain its handle for the normal ordered host drain; direct
callers must await shutdown for its result. Relay publication still follows
successful consumer admission. Router bootstrap checks stop again after
the worker starters, which may return a stopped-host no-op. Two focused
registration and cancellation regressions are authored, not executed.
Readiness and Prometheus use the same runtime snapshot for Outbox relay,
Outbox retention, and remote-executor reaper, including host-mode admission.
A composed process-local EventBus requires its EventForwarder in every
host mode, including API/SSR and registry-only when that bus exists. This
bridge persists local publications; it is not a general background
consumer. Both readiness and Prometheus use the same requirement and
liveness snapshot, and a missing required forwarder is not disabled.
Prometheus samples worker liveness after awaited dependency scrapes.
Focused cross-mode regressions are authored, not executed.
The cache reconciliation workers retain their independent serving-profile
requirements; they are not limited to general background-worker hosts.


Direct worker starters for Product Search channel repair, Notifications
outbox intake/candidate/fanout, Forum Search inbox/contract, Product Index
refresh, Social Graph Index, Comments TCP listener and Comments durable
source-retry audit handoff serialize their final stop-check → task spawn →
JoinHandle publication with the corresponding shutdown handle take,
via a process-local runtime registration lock. Durable broker opening, receipt
backfill and shutdown joins remain outside that lock. Product Search channel
repair also rejects stale/finished published workers and concurrent duplicate
starts; this fence prevents leaked local JoinHandles, not cross-process
duplicate delivery or automatic durable job recovery.


`apps/server` is the main backend composition root. The application:

- assembles platform modules, shared foundation crates, and host-level capabilities into a single runtime;
- publishes HTTP, GraphQL, Leptos `#[server]`, health, metrics, and related control-plane surfaces;
- remains a thin transport/wiring layer where domain logic has already been extracted into module crates.

RBAC persisted relation reads, tenant membership writes, role-mutation fact
collection, exact assignment checks, and active-administrator continuity live
in `rustok-rbac`. Server adapters own authenticated request evidence, user-field
persistence, caller transactions, outbox composition, cache invalidation after
commit, and process telemetry.

Request permission snapshots enter through an authenticated host adapter; HTTP
`RequestContext` consumes upstream trusted tenant/locale/channel/auth extensions.
A valid request snapshot preserves its permission ceiling, and persisted role-user
membership filters use the RBAC-owned `tenant_role_user_ids_query` subquery.
GraphQL `User.role` loads display slugs on demand through an uncached,
tenant-bound loader created per operation. Pending users share bounded RBAC
projections instead of issuing a membership query per row. The resolver
revalidates the original request authority before enqueueing and after the
result, while committed mutation receipts keep their recorded role.

Request-scope fast paths also evaluate membership in `RbacService`. After invalidation of a matching
snapshot, its scope-aware permission and role fallbacks now report unavailable
authority instead of using unscoped grants. Credential-bearing scopes also
expire terminally at their exclusive deadline or a failed Auth local clock
observation. This is not durable reauthorization; retry needs a freshly authenticated
scope, and a mutation may already have committed. The GraphQL schema also checks
the matching task-local scope before starting a normal root resolver. Nested
fields are not blanket-checked by that hook; protected fields such as `User.role`
perform their own revalidation. GraphQL role-grant
replacements advance the durable generation transactionally; after commit the
server role writer clears the local cache, invalidates the calling snapshot, and
attempts all-users fan-out. The compatibility role-membership invalidation path
joins both role and user rows to the requested tenant before clearing user
snapshots. These checks do not cover every immutable `AuthContext` consumer,
other tasks or replicas, and do not establish a transaction-spanning revocation
fence. See the
[request-snapshot decision](../../../DECISIONS/2026-11-02-invalidated-rbac-request-scope.md).

Tenant-bound channel REST handlers authorize against the authenticated
`CurrentUser.permissions` snapshot, including the OAuth token ceiling, rather
than looking up broader persisted user grants without a request scope. DLQ
list/replay scope is derived from the canonical top-level outbox envelope tenant
when present, with a nested-event fallback for legacy rows only. Replays repeat
the tenant predicate in the atomic status transition; the preceding read does
not grant permission to update a different tenant's event. The module-owned
Outbox admin counters apply the same canonical-first rule, so a conflicting
legacy nested tenant cannot reveal another tenant's counts.

Artifact purge previews call `ModuleControlPlane` owner projections. Data purge
accepts an exact installation, positive namespace revision, reason, and
idempotency UUID; the authenticated server supplies tenant/actor command
evidence. The host authorizer binds owner-derived context and reads current
persisted `modules:manage` grants on the owner-supplied write transaction
without permission-cache/request snapshots. The policy has no separate database
connection. Terminal replay after lifecycle serialization precedes mutable
owner target reads.
Preview/apply errors hide storage details and receipt integers are checked.
Lifecycle retirement and exact serving-instance collision checks do not prove terminal
traffic/job/write or atomic revocation fences. The server settings recovery
plaintext-tag cipher and permissive policy were deleted. Settings mutations
require a host-composed owner service from `GraphqlRuntimeInputs` and return
unavailable without it; previews disable apply readiness. The owner supports
shared policy/encryption ports. `ServerArtifactSettingsRecoveryAuthorizer`
uses the same transaction-bound direct-session and current `modules:manage`
authority as structured-data purge. It checks current authority before receipt
access and again at commit, while a separately supplied settings policy checks
the exact operation, retention, holds, secret continuity and terminal fences.
No grant or permissive policy is synthesized by the host; a deployment must
supply the independent policy explicitly. The Modules owner provides an explicit
[Vault Transit cipher](../../../crates/modules/rustok-modules/docs/README.md#vault-transit-settings-recovery),
not a default host service; production KMS/IAM provisioning, secret-handle,
retention, hold, and terminal-fence composition remain missing. Persisted RBAC
relation reading and current tenant-policy evaluation are owned by `rustok-rbac`;
the server retains cache integration, authenticated adapters, and telemetry.
Follow the owner plan and central rollback plan for these
open completion gates.

OAuth translation snapshots use the `rustok-auth` lifecycle enum directly.
Its serialized `active` and `archived` values match persisted owner lifecycle
spelling. Exact reads and each inventory page use one read transaction so the
application lifecycle and its localized copy come from the same committed
snapshot. PostgreSQL uses read-only repeatable read; SQLite uses its transaction
read snapshot.

REST invite acceptance retains its tenant/auth middleware boundary and skips
unrelated channel and guest-cart resolution. The early dispatcher calls the
registered controller. Both entry paths resolve the trusted request locale
inside that controller before decoding the bounded (64 KiB) JSON object.
The decoder requires a single JSON Content-Type (HTTP 415 otherwise).
Both entry paths delegate to the same lifecycle service. Invalid or oversized bodies return HTTP 400
without exposing credential values. Source regression authored, unrun.

Invite acceptance and user-admin revocation share a transaction-scoped
`auth_invites` row fence. The first committed transition wins; accepted invites
cannot be retroactively revoked, and replayed revocations do not publish another
`UserInviteRevoked` event. Invite acceptance resolves the host module-availability
snapshot before opening the transaction to avoid waiting for a second pooled
connection while holding the first. This snapshot is not a transactional module
policy fence; persisted issuer and role authority are checked in the transaction.
The locked destination's dynamic artifact grants are checked separately from
static permission delegation. User creation/replacement requires admitted
direct-session `modules:manage` in both request and live ceilings for an
artifact-bearing role. Administrative update/deactivation also checks all
current target memberships, including when no role was requested; the same
module administration gate applies to password, email, status and profile
changes. Self-service is unchanged. Invite issuance and acceptance reject such destinations
until the ledger can witness dynamic authority. Storage failures during role authority validation remain internal errors rather
than being reported as invalid invitations. Administrative user creation and
password replacement enforce the runtime's configured minimum password length,
matching public account lifecycle operations.

Registration, administrative provisioning, invitation and bootstrap account
creation share credential preparation before opening their write transactions.
Preparation uses Auth's canonical email and display-name normalization and
password policy. Trusted bootstrap marks verification inside the transaction
after admitting the active tenant.

OAuth authorization-code issuance, direct consent grants, client-credentials
exchange, code exchange and refresh rotation/recovery fence the active tenant
before locking the app and then the subject where applicable. Both direct
consent grant entrypoints use the same strict validation and clock admission.
Security-only revocations retain their app/subject order and can invalidate
credentials even when the tenant is inactive. This
prevents an exchange from committing a token against consent that was revoked
first, and prevents grants after an app or user becomes inactive. Token
exchange and refresh also re-read the active consent, scope coverage, and grant
epoch inside the issuance transaction after acquiring those locks, so a
concurrent consent re-grant or scope change cannot persist credentials from a
stale preflight snapshot. Manual OAuth
app edits mark lifecycle, credential, identity, and runtime-owned columns
`NotSet`; a stale edit cannot reactivate a revoked client or erase a newer
`last_used_at` value.

## Durable worker bootstrap liveness

A registered runtime handle is not evidence that its task is running. The
notification outbox intake, notification candidate/fanout, Forum Search inbox
and contract consumer, Product Index refresh, and Social Graph Index consumer,
plus the host's Outbox relay/retention, Auth retention, remote executor reaper,
SEO bulk worker, module transition watchdog and module artifact maintenance
start paths reject a retained handle whose Tokio task has terminated. The seven individually claimed consumers
apply this distinction in their initial, contested-reservation, and post-claim
checks. The other host workers check liveness under the serialized runtime
initializer. Artifact maintenance observes its registered handle in place;
a terminated handle remains visible for readiness and shutdown join accounting
rather than being taken and replaced. SEO constructs its actual owner service
(including the target registry) before spawning any host worker, not inside
the spawned task. Disabled SEO legs require no SEO composition.
A live handle permits idempotent
startup; a missing handle can be claimed once; a finished handle is an explicit
startup error rather than a successful no-op. The retained handle remains
available for shutdown joining and failure accounting.

These are process-local bootstrap/readiness protections, not an automatic
restart loop, a cross-replica leader lease, or proof of exactly-once external
effects. After an unexpected exit, restart the process under its supervisor;
owner-side durable receipts, uncommitted broker offsets, and reconciliation
rules still control which effects may be resumed safely.

## Mandatory platform baseline

For `apps/server`, the mandatory baseline consists of two layers.

Platform `Core` modules:

- `rustok-modules`
- `rustok-auth`
- `rustok-cache`
- `rustok-channel`
- `rustok-email`
- `rustok-index`
- `rustok-outbox`
- `rustok-tenant`
- `rustok-rbac`

Shared foundation / support crates used by the backend platform:

- `rustok-core`
- `rustok-events`
- `rustok-telemetry`
- `rustok-api`
- `rustok-runtime`
- `rustok-web`
- `rustok-fba`
- `rustok-cli-core`

`rustok-modules` is the mandatory module-platform control plane. The server
registers it as a Core module but must not own artifact lifecycle, marketplace
policy or executor selection; sandboxed execution is delegated to the neutral
`rustok-sandbox` foundation.

This is a foundation catalog, not a requirement that the production server binary depends on
every listed crate. `apps/server` should depend only on the crates needed for its active
runtime boundary. For example, Axum response mapping belongs to `rustok-web`, typed runtime
helper extraction belongs to `rustok-runtime` when needed, FBA descriptors belong to
`rustok-fba`, and CLI provider contracts belong to `rustok-cli-core` but command adapters
must stay outside the production HTTP runtime.

`rustok-api` remains the stable contract crate. Executable runtime helpers, Axum boundary
helpers, FBA metadata and CLI provider contracts must live in the dedicated foundation
crates above instead of accumulating in `apps/server` or expanding `rustok-api`.

The tenant-toggle logic applies only to `Optional` modules. `Core` modules should not be treated as switchable by host configuration.

The current generic `SettingsService` and `platform_settings` table are live
migration-target surfaces, not a reference owner model. They mix tenant categories
whose semantic consumers belong to Email, Auth, tenant locale policy, and platform
runtime components, and validation is still partial. Writes now commit settings and
the generic settings-change event in one transaction through `publish_in_tx`, and
`schema_version` is a real optimistic-concurrency revision: GraphQL reads expose
`schemaVersion`, admin updates must send `expectedSchemaVersion`, and stale writes
fail with `CONFLICT` instead of silently overwriting another admin. Revision
concurrency does not turn this generic bag into an owner-specific migration
contract. New owner settings must not extend this bag. Follow the accepted
[Settings and Configuration Architecture](../../../docs/architecture/settings.md)
for the owner cutover, secret handles, activation state, and transactional event
requirements.

**Superseded:** Channel now proves frontend identity only. Module availability is
platform/Tenant/maintenance policy, with no Channel input. Historical channel
decisions below describe the retired architecture, not a current contract.

Effective module policy remains owner-resolved in `rustok-modules`. When a
request has a channel resolution, the server/channel adapter forwards a
validated `ModuleEffectivePolicyChannelInput` to
`EffectiveModulePolicyService::resolve_for_channel`; channel lookup and
channel-owned storage stay in `rustok-channel`.
Operational maintenance is forwarded through the same context facade as a
revisioned module-scoped or global snapshot; active maintenance denies serving
without changing tenant enablement rows.
Node readiness is forwarded as the same owner context and must observe the
base policy revision before the server accepts the final policy revision.
For dynamic artifact execution, every serving server additionally requires a
stable non-nil `RUSTOK_ARTIFACT_NODE_ID` UUID. The server passes the exact
already-resolved installation to `rustok-modules`' durable observed-assignment
gate before non-lifecycle CAS/sandbox execution. The gate compares payload
kind and admitted media type as well as the digests and revisions. A missing,
degraded, stale, or identity-mismatched assignment denies execution; the
sandbox worker receives only the scoped execution request and does not gain
database, module-policy, AI, or product access. The runtime uses a bounded
digest-keyed verified CAS cache (`RUSTOK_ARTIFACT_NODE_CACHE_MAX_BYTES`, default
64 MiB) and rehashes every hit before any sandbox request. The authenticated
agent transport is deployed independently through
`rustok-artifact-node-controller`; deployment topology and agent materialization
remain separate unfinished control-plane work.

## REST transport correctness

The shared host UUID idempotency header parser now accepts bare UUIDs and
one matched pair of quotes, rejects malformed quoting and duplicate values,
and preserves required versus optional admission for registry and artifact
routes. Artifact JSON content-type matching accepts case-insensitive
`application/json` and rejects duplicate headers when a JSON body is required.
Database record-not-found errors (direct or wrapped by core) retain HTTP 404
and `not_found`, but their internal text is replaced with the fixed public
message. Focused regressions are authored, not run.

The main-server CSP classifier matches reserved API and operator route families
on path-segment boundaries. Registry mutations under `/v2/catalog`, protocol
discovery under `/.well-known` and the build WebSocket use the strict API policy
without UI nonce or report-only headers. OAuth browser documents are a narrow,
method-scoped exception: `GET /api/oauth/authorize` and `POST /api/oauth/consent`
receive an isolated deny-by-default policy with a per-response style nonce and
`form-action 'self'`; OAuth JSON/token methods, including `POST /api/oauth/authorize`,
remain on the strict API policy. The GraphQL Playground at `GET /api/graphql`
is available only outside production security mode; its HTML bootstrap receives
a nonce and a dedicated policy limited to jsDelivr, Google Fonts, and same-origin
HTTP/WebSocket connections. Its HTML is `no-store`; release/production builds
return 404, while `POST /api/graphql` remains strict API. Focused classifier,
rendered-HTML and HTTP middleware regressions are authored but unrun.

The CSP report collector accepts legacy browser reports containing both
`effective-directive` and `violated-directive`, preferring the nonblank
effective value for bounded telemetry. The 512-byte location limit applies
to serialized origins and opaque URL schemes; unknown opaque schemes are
replaced with a fixed marker, not copied into logs. Both report formats require
an object body and a nonblank directive; only the exact known script/style
directive names and their elem/attr variants enter those telemetry buckets;
legacy directive source lists are ignored for classification. Multiple
Content-Type header fields are rejected with HTTP 415 before report parsing,
including duplicate equal values.
Rate-limit Redis failures carry only fixed operation diagnostics or timeout
information across REST, readiness and GraphQL; backend reply text is not
propagated. See the
[CSP collection contract](../../../docs/security/csp-report-only-inventory.md).
Focused parser and middleware regressions are authored; execution remains
with maintainer verification.

The legacy commerce `ApiErrorResponse` adapter returns actionable client HTTP
statuses for invalid price/options/variants (400), missing products, variants,
or shipping profiles (404), and duplicate identifiers or shipping-profile
slugs (409). Server-side commerce failures are logged internally; their
HTTP 500 payloads contain no raw database/provider diagnostics. Wrapped
`RichError` categories retain meaningful HTTP status codes, but only the
explicitly declared safe `user_message` is returned to clients; internal
message text and structured metadata remain private.

The shared `rustok-web::ErrorBody` also carries optional exact owner `retryable` advice.
`Error::Http` delegates that body/status unchanged, including explicit false; other host errors
without a declared owner decision omit it rather than classify retryability from HTTP status.
The canonical DTO derives its OpenAPI schema (optional non-nullable boolean); Commerce error
references reuse it. Advice is not durable outcome or replay/key authority. Two new host
error-delegation functions and one composed-OpenAPI regression function are unrun; see the [HTTP contract](../../../docs/architecture/api.md#http-error-retry-advice).

`GET /api/users?search=...` matches user-supplied percent signs, underscores,
and escape characters literally, rather than interpreting them as SQL LIKE
wildcards. Pages past the result count return an empty `users` array without
issuing an oversized OFFSET query.

REST and cookie-session login audit the effective client IP using the host's
configured trusted-proxy chain. Untrusted forwarding headers cannot override
the observed peer address.

Production CORS authorization has no implicit loopback fallback.
`RUSTOK_HOST` and `APP_HOST` are bind-host hints, not browser-origin grants,
and are used as a fallback only in development. Without a valid
`RUSTOK_CORS_ALLOWED_ORIGINS` or `/rustok/cors/allowed_origins` list,
the production CORS layer emits no `Access-Control-Allow-Origin` header,
including for `http://127.0.0.1:5150`. Explicit origins must be valid
HTTP(S) origins without URL credentials, paths, queries or fragments;
invalid configuration entries are ignored with a bounded error code.
Explicit environment origins take precedence over settings origins, which
take precedence over development bind-host hints. An explicitly empty or
entirely invalid allow-list grants no cross-origin access even in development;
default development origins apply only when no origin policy is supplied.

OAuth discovery and startup share one issuer validator. It rejects malformed
absolute URLs, non-root literal paths (including normalized dot segments),
userinfo, query, fragment, controls and backslashes before URL normalization.
The configured issuer string is preserved exactly in JWTs and discovery.
JWT-only deployments retain their independent issuer policy.
Unspecified bind addresses (IPv4 `0.0.0.0` and IPv6 `[::]`) are
rejected even when supplied as explicit CORS entries: they are network
listeners, not browser-authorized origins. IPv4-mapped unspecified IPv6
addresses are also rejected; other explicitly configured origins retain their
existing policy. Explicit environment and settings
entries reach the same origin validator without bind-host rewriting.
Validation rejects raw non-origin components before URL normalization can
erase them (including dot-segment paths, backslashes and control characters).
The development-only bind-host fallback retains loopback normalization.
This changes only cross-origin browser permission; it is not an HTTP
authorization or same-origin request gate.

These host security gates use the shared production-security mode: every release
binary remains fail-closed even if `RUSTOK_ENV` names `staging`; only debug
builds may use development fallbacks. Host startup and router composition apply
the same predicate to database, HTTPS/HSTS, JWT, tenant-profile validation and
CORS, so a release build never regains local-origin fallbacks through a
non-production environment label.

When Redis rate limiting is enabled, startup accepts the same explicit
`rustok.cache.redis_url` that `CacheService` uses, ahead of the
`RUSTOK_REDIS_URL` / `REDIS_URL` environment fallback. A blank YAML value
continues to defer to the environment resolver; rate limiting and cache
construction therefore cannot disagree about whether a Redis target is configured.

The deployment field `rustok.cache.mode` accepts `auto` (default),
`memory` (aliases `in-memory`, `moka`) and `redis`. Auto preserves the
historical target resolution. Memory never consults Redis environment
variables; an explicit Redis URL or enabled Redis rate limiter is a
configuration error in memory mode. Redis mode requires a target even if
rate limiting is disabled. A programmatically constructed invalid Redis
runtime remains degraded, and shared invalidation/generation operations
cannot acknowledge local-only success. The legacy Redis URL-present
metric means Redis is requested, not necessarily that a URL was supplied.
Ordinary adaptive values retain their existing fallback contract. Changes
to deployment policy and target require restart; this is not hot rebind.
Focused resolution, configuration and missing-client tests are authored,
not executed.

The Cache settings API (single read, aggregate read and update response)
projects the registered CacheService's resolved target, not a new
environment lookup or the tenant's stored mirror. A write may mirror that
target only; redundant input host/port fields cannot replace the canonical
runtime fields in storage. The revision remains the stored CAS revision.
Malformed Redis URLs are omitted from client documents rather than
returned with possible credentials; a configured but invalid target
still reports Redis mode and unhealthy runtime status, not memory mode.
Changing the configured target still requires restart. Focused regressions
are authored, not executed.

All Tenant profiles share [one resolution cache](CACHE_STAMPEDE_PROTECTION.md)
from the runtime CacheService. Hits reuse decoded values. Cold reads and
negative entries use the existing service-selected backends and generation
policy. Locale snapshots use the same service with per-tenant versions.
Tenant hit/miss, negative-cache and coalescing counters are now replica-local
in every backend mode. They do not execute Redis INCR/GET or change counter
authority during Redis failure and recovery. Aggregate these counters across
replicas in Prometheus rather than summing a Redis-wide counter exposed by
each replica. Existing backend occupancy/eviction stats retain their backend
contract. No Redis data migration is needed. Focused counter regression
authored, not executed.

The module event dispatcher and its four startup-owned recovery workers
(paid-order labels, marketplace financial, payment-provider events and
product-media release) now share one per-runtime synchronous registration
lock with their corresponding shutdown handle snapshots. A direct
`spawn_module_event_dispatcher` caller can no longer publish a new
dispatcher after the stop signal has been issued and shutdown has
already inspected its handles. The stop condition is checked under
the same lock that guards dispatcher start, publication and take.
Concurrently started dispatchers and child workers remain protected by
typed startup reservations. The product-media starter now also uses a
drop-safe reservation, releasing a rejected attempt instead of leaving
a permanent no-handle marker. All four recovery starters now resolve
liveness, reservation and handle publication under that same registration
lock. Repeated bootstrap returns an error for a terminated handle or an
interrupted shutdown admission, rather than claiming a successful start.
The existing handle stays owned by shutdown; process restart is required.
Missing optional dependencies still release their reservation for retry.
No worker restarts or event-delivery contracts are changed.

The in-process `EventBus` forwarder and `TransactionalEventBus`
now obtain their `Arc<dyn EventTransport>` from one atomic,
process-local runtime singleton resolver. A caller that loses a
first-insert race cannot continue writing through its discarded
default `OutboxTransport` while other publishers use the winning
configured transport. Explicitly preinstalled transports remain
authoritative; the change does not add retries or alter the selected
delivery profile.

The host cache resolver likewise uses the atomic typed runtime singleton API,
rather than returning a private fallback after a failed insertion. Concurrent
bootstraps share the registered local invalidation bus; independent runtime
contexts retain separate buses. The contention regression observes channel
identity without contacting Redis. Redis URL precedence and blank-value tests
remain in the cache owner, where the pure resolver avoids changing the
process-wide environment. These source changes have not been compiled or tested.

Tenant resolution HTTP failures now return bounded static client
messages. The status and error code still distinguish missing/conflicting
tenant headers, invalid hosts, invalid identifiers, base-domain slug
requirements and not-found outcomes, but no request-supplied Host, tenant
slug, header name or private validator detail is interpolated into the
response body. This mirrors the already sanitized tenant-context load
error surface and leaves internal typed errors intact.

Subdomain resolution selects the longest matching configured base domain
before validating the tenant label, regardless of typed settings order.
A host exactly equal to any configured base is reserved and never resolves
as a tenant beneath a broader base. Nested labels beneath the selected
base remain invalid; they do not fall back to another base. This preserves
the existing case-insensitive, segment-delimited host contract and the
single-label rule for both deserialized and directly constructed settings.
Unit and middleware integration regression sources are unrun.

Positive tenant cache envelopes are not identity or activity proof.
Before cache fill and before returning a hit, filled or coalesced context,
check the requested UUID, slug or host against the returned payload, reject
nil UUIDs and require active state. A selector mismatch maps to the existing
sanitized cache-unavailable error; an inactive matching tenant is forbidden.
An invalid fresh value cannot populate the positive cache. No wire schema,
TTL, generation or negative cache changes are required. This is a semantic
payload check, not a durable active-state read: a stale matching active
snapshot still depends on timely generation invalidation. In-memory typed
cache regression source is unrun.

The HTTP root trace span now rejects malformed or oversized
client-supplied `x-request-id`, `x-correlation-id` and W3C
`traceparent` values. Only canonical UUID/32-hex correlation
identifiers and valid fixed-format W3C version-00 trace context appear
in logs; all others render as `-`. Unrecognized HTTP extension
methods are reported as `OTHER`, preventing user-controlled method
bytes from entering traces. This does not rewrite the original
headers or change downstream request-ID propagation.

HTTP edge tracing and middleware diagnostics now emit only a fixed
`path_group` (for example `/api/:request`, `/admin/:request`,
`/graphql`, or `/health/ready`) rather than the raw URI pathname. URL
segments can contain user and token identifiers, so route-specific metrics
continue to use Axum's matched template separately after routing; the
trace layer cannot see the matched template before routing. The change also
covers metrics auth, both rate-limit entry points, tenant resolution,
auth-context, channel, locale, security headers and registry artifact/publish
authorization. All those middleware use the shared bounded path vocabulary;
custom methods in registry diagnostics use the bounded method vocabulary.
The original request pathname still drives routing, security-header
selection, request authorization, tenant/locale policy and rate-limit matching.
The unmatched-route fallback and embedded-admin URI-rewrite diagnostics also
use the same bounded path family rather than logging raw URL segments.

HTTP edge settings are bounded before reaching Tokio:
`RUSTOK_HTTP_REQUEST_TIMEOUT_SECONDS` defaults to 30 seconds and is capped at
600; `RUSTOK_HTTP_UPLOAD_TIMEOUT_SECONDS` defaults to 300 seconds and is capped
at 3,600; `RUSTOK_HTTP_CONCURRENCY_LIMIT` defaults to 512 and is capped at
16,384. Zero or malformed values use the defaults, while oversized values are
clamped with a warning. Request and upload timeouts are captured together
when the HTTP router is composed; constructing another router cannot modify
an existing router's budgets. The standalone timeout middleware retains its
separate compatibility defaults. The concurrency quota uses a single semaphore shared
by all route services in one composed HTTP router, not a quota per endpoint.
The permit spans response body production, including streamed frames, rather
than ending at response headers; queued admission consumes the request budget.
The request-to-response-header deadline is checked before and after each
handler poll. A non-yielding poll that completes after expiry cannot publish
its late response: the edge returns the canonical HTTP 504 envelope. This
cannot preempt synchronous work, prove rollback of committed effects, or
bound streaming body production after timely response headers. The focused
late-poll regression is authored but unrun.
Only POST `multipart/form-data` requests to `/api/media` or `/api/media/`
and PUT requests matching the exact registry artifact route grammar receive
the extended upload timeout budget; repeated separators and unregistered
registry trailing slashes do not qualify. Active rate-limit windows are normalized to 1 second
through 365 days for both memory and Redis backends, with fractional durations
rounded up to millisecond precision; disabled limiters remain disabled.
Redis rate-limit counters without an expiry are repaired in the atomic script.
Nonpositive or noncanonical stored counters are rejected without incrementing
them; a missing expiry on such a counter is repaired so it can recover after
the window. Invalid counters or expiry replies fail closed with backend
unavailable.
Redis uses millisecond TTLs, and memory/Redis reset headers round up to whole
seconds so clients are not instructed to retry before the window actually ends.

A cancelled or failed direct bootstrap closes HTTP/WebSocket and worker
admission synchronously before scheduling the existing runtime drain. The
terminal signal is isolated to that runtime; a fresh context remains usable.

The host validates and builds the database pool options before connecting. An
omitted or zero `max_connections` uses 10 for PostgreSQL and 1 for SQLite, based
on the resolved database URI. Explicit values may not exceed 1,024, and
`min_connections` may not exceed the same effective maximum applied to the
pool. Database `connect_timeout` is capped at 300,000 ms and `idle_timeout` at
86,400,000 ms. Zero disables the idle timeout, not the separate connection
lifetime limit. Out-of-range values fail startup. The production database
endpoint and credential gates also validate effective PostgreSQL URL query
overrides (`user`, `password`, `hostaddr`) and relevant libpq environment
fallbacks, not just the URL authority, and reject percent-encoded socket
paths and ambiguous repeated security selectors. An enabled remote Registry
executor requires positive lease and requeue intervals bounded to 24 hours;
invalid settings fail host initialization and direct transport admission rather
than overflowing a lease deadline or silently polling at 1 ms. Guardrail
token presence uses the same normalization as runner authentication.

OAuth browser-consent forms preserve absent optional `scope` and `state` values
across GET-to-POST submission. The HMAC also binds the effective scope set
displayed on GET so a changed default scope policy cannot silently expand the
authority approved by the user on POST. Cookie-authenticated browser authorization GETs never issue a
code, even for first-party apps or previously consented third-party apps; they
always render a short-lived HMAC-CSRF confirmation form. For cookie-backed flows, the code is issued
only after the confirmation POST, and consent is written only when the app
requires it and the current grant does not cover the requested scopes. The
non-ambient explicit Authorization-header path retains its pre-authorized fast
path. OAuth protocol `server_error` and `temporarily_unavailable`
are emitted as HTTP 500/503, rather than misleading client-side 400 responses.
OAuth client database lookup failures also become sanitized HTTP 500 errors, not
misleading `invalid_client` / HTTP 401 responses.
All `/api/oauth/*` and `/api/auth/*` responses, including consent HTML,
authorization redirects, invite acceptance, userinfo, and early failures,
carry `Cache-Control: no-store` and `Pragma: no-cache` at the outer HTTP
edge. The same policy covers `POST /api/graphql` and the entire reserved
`/api/fn` route family, including early failures, because both transports can
return credentials and private identity data. Playground and schema GETs
retain their independent policy unless they emit a cookie. Any composed host
response carrying Set-Cookie also receives no-store/no-cache, including
rotation and deletion on SSR document routes; existing cookie fields are
preserved. Cookie-free responses outside these credential surfaces retain
their own cache policy. This is an HTTP response cache guard, not a change to
authorization, SSR admission or internal application caching.
Cookie-session refresh and logout require
exactly one `x-rustok-session-request: 1` field; repeated or conflicting
fields are rejected before session mutation.

Direct refresh and bulk session revocation acquire the tenant-scoped user
mutation fence before session locks. The initial refresh digest lookup is a
non-authoritative routing hint; state is rechecked under lock. History-only
replay reserves the SQLite writer before reading evidence. Bulk self-service
revocation rechecks the current session under lock. Single-session revocation
reads the exact live target under existing fences, requires one affected row
and verifies the complete expected persisted row before commit. Suppressed
or changed settlement aborts rather than returning normal false/success.
SQLite fault-injection regressions authored, unrun. PostgreSQL contention and
mounted verification remain pending.
Exact session revocation writes and full-row settlement now also cover both
logout paths and historical refresh replay; logout verifies after the outbox
write, and replay preserves the locked row except for the revocation markers
and predecessor digest removal. A mismatch aborts the owner transaction.
SQLite fault-injection regression sources are unrun.
Bulk revocation retains exact expected target rows and the excluded row,
checks the affected count and full-row settlement, and rejects remaining
unrevoked targets. Credential-changing owners carry the receipt through
subsequent mutations and outbox writes and recheck before commit. No additional
row locks are taken by the final reads. SQLite fault regressions are unrun.

Direct-session rotation records the outgoing hash and its rotation time in
`session_refresh_history` atomically with replacement. Replay of any recorded
generation outside grace revokes the current tenant-scoped session. The previous
hash remains a projection for logout with the immediately preceding cookie;
history is deleted by the session foreign-key cascade. Rotation no longer
trusts UPDATE RETURNING as the final row: compare the full expected session
and matching outgoing history after RBAC resolution and signing before
commit. Recovery compares the unchanged session and admitted history.
SQLite AFTER-trigger rollback and same-proof retry source regression is unrun.
Migration and regressions are authored, unrun.

Cookie-session login, registration and refresh use the remaining persisted
refresh-session lifetime for cookie Max-Age. Login and registration finalize
the lifetime after policy resolution and transactional event publication.
Login and registration verify the exact independently prepared session birth
before issuance and after event persistence. Login also compares the expected
account credential/lockout/login state and registration checks validated
account data and exact Customer membership. Mismatch aborts the transaction.
Rotation uses the verified replacement row, and recovery retains its original
deadline. All three reject less than one whole second remaining before commit.
This is a pre-commit lifetime snapshot, not a guarantee against later commit
or network latency. Source regressions authored, unrun.
The absolute 90-day lineage cap
is not extended when a session is rotated, and unrepresentable persisted
timestamps fail closed rather than panicking. Initial issuance persists
the earlier sliding or absolute deadline. REST session lists and login
history and the GraphQL/native lifecycle session projection report the
effective deadline through the shared session model, including for legacy
rows with a later stored sliding expiry. Source regressions are unrun.

When `settings.rustok.features.email_verification` is enabled, an unverified
user cannot use a previously issued direct or delegated access token. The
authentication boundary rechecks the persisted user verification state for
every access-token resolution; OAuth authorization-code exchange and refresh
also recheck it while holding the subject mutation fence. Service
client-credentials tokens are unaffected. Registration may return an initial
token bundle, but those user credentials remain unusable until the address is
verified; after verification, a still-live registration session can be used.
Invitation acceptance and administrative account creation also dispatch the
verification challenge after their account transaction commits. An
administrative email change resets `email_verified_at`, sends a new challenge
to the new address, and sends a security notification to the previous address
only when that mailbox was previously verified. These deliveries are
best-effort post-commit effects; they never mark the new address verified.

Cookie-session logout treats a missing, expired, or already-revoked refresh
token idempotently, but returns a failure when revocation persistence or
transactional event publication fails. The server must not claim logout
success while a refresh token could remain valid. Expected-lineage logout locks
the retained tenant/session row even after revocation and proves the presented
current, previous or historical digest before reporting an inactive session.
The cookie transport can therefore confirm a retry without another revocation
or event; a wrong credential or tenant still conflicts. Other session-id
lookups retain the unrevoked-row predicate. Regression extended, unrun.
Session-id logout now locks
the active row before building its revocation update (PostgreSQL/MySQL row lock;
SQLite write fence before read), so a concurrent refresh cannot be overwritten
by a stale ActiveModel snapshot. A cookie containing the
immediately previous refresh token (for example, when a rotation response
was lost) also revokes its still-live successor session under the same row
lock. Refresh-reuse detection retains every recorded outgoing digest in
session-owned history and acquires the user fence before the session lock.
During the exclusive 30-second grace, only the immediately previous digest
with the original secret retry proof may recover its current successor;
a retry with the already-updated cookie and matching proof also recovers it.
Recovery preserves the history and refresh deadline and signs a fresh RS256
access JWT. Other duplicates conflict without revocation in grace; post-grace
historical replay revokes the lineage. No raw token or proof is persisted.
Raw REST and GraphQL HTTP use the same `x-rustok-refresh-retry-key` header.
Cookie REST instead issues one HttpOnly token/seed envelope and derives the
generation-specific proof from the independent seed, resolved tenant UUID
and presented bearer; caller-provided proof headers are rejected. Next Admin
relays this envelope and direct Leptos CSR uses browser Web Locks. Cookie
mutation responses are no-store; malformed/empty/bare cookies are rejected
rather than treated as absence. Coordinate server and BFF deployment and
revoke old sessions. Mounted browser and multi-replica evidence remain pending.
See the [Auth owner contract](../../../crates/modules/rustok-auth/docs/README.md#direct-session-refresh-history-and-recovery).
Multiple cookies with the
`rustok-session` name are rejected, including across repeated Cookie headers,
rather than selecting an order-dependent token. First-party session validity,
new issuance and refresh rotation enforce the original 90-day absolute expiry
(including legacy rows without an explicit deadline). Auth lifecycle mutation
lookups reserve SQLite's write lock with a predicate-matched no-op update before
reading the user/session row; PostgreSQL/MySQL use row-level FOR UPDATE.
Login, profile changes, password changes, refresh rotation, reuse revocation,
and both logout paths therefore do not rely on SQLite's unsupported row-lock
syntax or a deferred read-to-write upgrade. OAuth token issuance also reserves
the SQLite writer by known client/subject IDs before reloading current state;
OAuth admin mutations and admin user mutations use the same write-first fence
by tenant/app or tenant/user ID.
Failed dummy Argon2 hash
initialization propagates as an internal auth error rather than substituting
an empty hash.

OAuth refresh requests may retain the original scopes by omitting `scope` or
request a non-empty subset of the currently authorized scopes. Authorization
and client-credentials requests also preserve scope presence: omission selects
the configured default, while an explicitly empty or whitespace-only value
fails with `invalid_scope`. Consent grants must contain at least one scope.
Token issuance and rotation also reject empty stored scope grants: omitted
scope never bypasses validation of the selected default, and authorization
code exchange cannot consume a code with an empty decoded scope list.
Existing access-token admission and its empty-permission semantics are unchanged
for well-formed grants.
Authorization-code issuance independently checks the exact stored code and
its locked app, user, direct session and applicable consent after code insertion
and before the final clock check. Unexpected state aborts the transaction,
including a consent grant made during browser approval.
Consent grant/re-grant and revocation share exact token/code/consent target
snapshots under the existing owner locks, affected-count checks and full-row
readback in bounded batches. Re-grant requires exactly the new expected active
consent and no pending old credentials. Browser approval repeats the receipt
check after code insertion, allowing only the separately verified new code.
Standalone grants recheck the locked app and user. SQLite source regressions
are unrun.
OAuth application policy and lifecycle changes retire every outstanding
access/refresh registration, pending authorization code and active consent
under the app mutation fence. The revocation writer snapshots the exact
tenant/app target rows, checks all affected counts and re-reads complete
terminal rows in bounded batches; any suppressed, rewritten or deleted row
aborts the enclosing policy/deactivation transaction. It also verifies that
no live token, unused code or active consent remains. SQLite trigger regressions
cover all three credential tables; authored, unrun.
Stored authorization-code and consent scopes are decoded as complete JSON string
arrays. A malformed element rejects the entire grant, including during locked
token issuance and access-token consent admission. Consent lookups report an
error rather than treating corrupt persisted consent as missing or valid.
Focused regressions are authored but not executed.
The `refresh_token` grant is valid only when the app also declares
`authorization_code`. The server persists narrowed scopes on rotated
credentials. Reuse detection revokes the scoped OAuth token family; on a
persistence error it returns `server_error` rather than swallowing the failed
security effect. Automatic durable retry after the client stops retrying is
not established. The 30-second reuse grace suppresses family revocation
for a likely concurrent duplicate; without proof the request receives
`invalid_grant` and cannot recover the replacement. Proof-bound recovery
returns only the matching live successor within the original grace window.
A proof-bearing request already admitted while live or in grace cannot
become fresh replay evidence merely by losing the tenant/client issuance
fence or the consumption CAS. A new post-grace presentation still requires
replay revocation, even with a proof header. Regression sources unrun.

RBAC cache invalidation serializes local and Redis event application, periodic
reconciliation and durable watchdog recovery through one runtime-owned gate.
A tracker offset from before a database restore cannot advance a lower
durable checkpoint; events beyond the recovered checkpoint trigger a full
cache clear against the database generation until the tracker catches up.
Even a contiguous event must corroborate its generation against the current
database before acknowledging targeted invalidation. If the durable marker or
shared checkpoint disagrees, clear the entire cache through the observed
database marker; never acknowledge an event ahead of it. This prevents a
premature offset from hiding a later committed change with the same number.
A restored database that already reproduces the same generation is not
distinguishable by a scalar marker alone; coordinated restore remains required.
If the durable read itself fails, both listener recovery/reconciliation and
the watchdog clear permission snapshots and advance cache fill tokens without
acknowledging an unknown generation. The error remains visible and the last
confirmed checkpoint is preserved; the watchdog also retries pre-install
missing state. This protects local checkpoint ordering, not in-flight request
snapshots or cross-replica delivery latency. Source regression authored, unrun.

GraphQL request-preparation policies classify only the operation selected by
`operationName` (or the sole operation when no name is required). The selected
operation is an execution selector, not an authorization grant: field permissions
remain enforced by server-owned policy. Preflight classifies the parsed
executable document even when the request has no source text (for example,
a server-supplied pre-parsed document); empty source is not a policy exemption.
A request with neither source nor a parsed document fails parsing.
Fragment-spread classification is cycle-safe because host preflight runs
before GraphQL's normal document validation. The host security policies share
an explicit worklist rather than recursive fragment expansion, preserving root
field scope and Forum traversal context without stack growth on long chains.
Tenant argument classification also uses a worklist for nested literal and
variable values, scans each nested variable once per selected operation, and
stores distinct tenant IDs. A direct tenantId use is still checked separately.
Security-policy diagnostics record operation-name presence and requested tenant
count rather than raw request-controlled names or tenant ID lists.
GraphQL's own validation and execution limits remain separate. Source regression
tests for long chains and context-sensitive cycles are present but unrun.

## Runtime surface

- Generated FBA administration uses the same host delegation handle for
  GraphQL and native Leptos server functions. It requires the authenticated
  request scope, revalidates the original credential and module policy, and
  delegates one tenant-wide owner permission for the resolved user. Each
  retry runs this check again. The owner controls the transaction and any
  previously committed receipt.
- `/api/graphql` and `/api/fn/*` are parallel transport layers; Leptos server functions do not replace the GraphQL API.
- `/api/graphql/schema.graphql` publishes the assembled SDL schema without tenant context for contract tooling; full introspection is exported via POST request to `/api/graphql`. Both snapshots are part of reference artifacts alongside OpenAPI JSON/YAML.
- Embedded UI is no longer considered an unconditional part of the backend binary: `rustok-admin` and `rustok-storefront` are linked only with compile-time feature flags `embed-admin` / `embed-storefront`, not merely by their presence in the workspace.
- Commerce OpenAPI/REST surface on `/admin/*` now includes the first post-order refund contract built on top of `payment-collections`; the host publishes these routes, but the refund lifecycle remains domain-owned in `rustok-payment` and `rustok-commerce`.
- Guest-cart HTTP capability parsing and response emission belong to
  `rustok-cart::guest_access_http`; the server only composes that owner adapter.
- Commerce surface is no longer a compile-time baseline for any server build: `controllers::commerce`, commerce-specific error mapping, and the commerce fragment in OpenAPI live only with `mod-commerce`, so a reduced/headless host can build without the ecommerce transport layer.
- Content REST/OpenAPI surface for `blog`, `forum`, and `pages` is also no longer an unconditional part of the host binary: the corresponding server controllers and OpenAPI fragments are included only with `mod-blog`, `mod-forum`, and `mod-pages`, so a module-sliced build does not have to pull in other content transport dependencies.
- Core-only host builds retain Auth User custom-field reads without compiling
  the Flex write-admission adapter or Taxonomy Category authority. The
  selected Flex and Taxonomy profiles compile their corresponding owner
  participants and policy fences; no optional owner is synthesized when absent.
- `flex` attached field-definition and standalone schemas/entries GraphQL are published via `/api/graphql`, while standalone REST remains at `/api/v1/flex/schemas*` when `mod-flex` is composed; disabled builds do not mount this REST surface and do not advertise its paths in the generated OpenAPI document. This is a live tenant-scoped surface with separate `flex_schemas:*` and `flex_entries:*` permission gates. GraphQL query/mutation roots, runtime handle, and DTO belong to `flex::graphql`; roots are included in the schema via `[provides.graphql]` manifest codegen, and the server builder registers only `FlexGraphqlRuntime` on top of concrete `FlexStandaloneSeaOrmService`, `FieldDefRegistry`, DB handle, and cache adapter. REST request/response DTO, command mapping, and view mapping belong to `flex::rest`; attached field-definition row-to-core/view/command mapping, create guardrails, persisted JSON shape helpers, persisted type-name normalization, lifecycle events, and cache invalidation event taxonomy belong to `flex::registry`; the server is the Axum/SeaORM adapter.
- Health/observability surface is published via `/health*` and `/metrics`.
- Module/runtime wiring relies on `modules.toml`, `rustok-module.toml`, and generated host integration.
- Optional module REST/GraphQL surfaces are mounted only from owner-owned crate entrypoints,
  declared in `rustok-module.toml` (`provides.http`, `provides.graphql`) and `modules.toml`.
  OpenAPI fragments for optional modules also live in owner crates and are merged by the server
  as ready-made documents, without enumerating module-owned handlers/DTO in `apps/server`.
  `apps/server/src/controllers/<module>` and `apps/server/src/graphql/<module>` are not
  valid composition points for optional modules; the source guard `module_surface_boundary_guard`
  prevents the return of server-owned shims.
- Shared content canonical query and cross-module conversion mutations also arrive as ready-made
  GraphQL roots from `rustok-content` and `rustok-content-orchestration`; the host does not own their resolver/DTO.
- `rustok-content-orchestration` is registered by the host as `SharedContentOrchestrationService`,
  constructed from explicit DB and `TransactionalEventBus`; conversion GraphQL resolvers read this handle from schema data,
  not through framework-owned application context.
- Auth lifecycle and OAuth GraphQL query/mutation/types belong to `rustok-auth`; auth, OAuth and users REST request/response DTOs and OpenAPI schema derives also belong to `rustok-auth::rest`. The server implements only `AuthLifecyclePort`/`OAuthAdminPort` on top of persisted lifecycle/OAuth/email services, registers the corresponding runtimes in shared runtime extensions, and keeps auth/OAuth/users HTTP controllers as route/extractor/response adapters that re-export or import owner DTOs for Swagger and route compatibility. `AuthLifecycleService` accepts only `ServerRuntimeContext` and an explicit `AuthConfig`. `ServerAuthLifecycleProvider` receives explicit `ServerRuntimeContext`, `AuthConfig`, and mailer handle; `CurrentUser`/`OptionalCurrentUser`, `auth_context` middleware, and RBAC permission extractors use a narrow `ServerAuthRuntime`.
  Auth lifecycle GraphQL/native self-service operations consume the canonical `AuthPrincipalKind`; direct-session operations fail closed for delegated OAuth and service principals instead of inferring direct-user status from `session_id` presence.
  REST password-reset and (when enabled) email-verification requests, plus GraphQL `forgotPassword`, keep generic responses and run the shared fixed-cost Argon2 lookup mask regardless of account existence. The dummy hash is prewarmed on the blocking pool during host initialization before requests are served; new recovery transports must reuse this helper.
- With `mod-ai`, the server composes the AI query, mutation, subscription, and schema data factory
  from the AI package manifest. AI is a required runtime extension in distributions that include
  it. Its runtime registration stays with the distribution. The schema data factory builds the
  AI runtime from the host context, including deployment-selected owner read ports for checkout
  status and Product catalog projection. The Leptos admin adapter uses the same AI runtime factory.
- MCP GraphQL query/mutation/types and REST/control-plane DTOs belong to `rustok-mcp`; the server composes the owner `McpPersistence`, registers `McpManagementRuntime`, and adapts REST through the same `McpManagementPort` as GraphQL and native admin. The host supplies principal facts, tenant module availability and the authorized workspace publisher.
- Content GraphQL dataloaders for `nodes`, `node_translations`, and `bodies` live in
  `rustok-content`; `apps/server` only registers owner-owned loader types in the schema builder.
- System GraphQL may publish media usage, but reads it through `rustok-media::load_media_usage_snapshot`,
  without directly importing module-owned media entities.
- Settings and system GraphQL resolvers receive `ServerRuntimeContext`, DB, and schema-owned
  `TransactionalEventBus` through GraphQL data. They do not extract or adapt a framework-global
  application context.
- Module event dispatcher startup requires `EventRuntime` before launching any
  dependent Product Media release, Commerce paid-order label, marketplace financial,
  or Payment provider recovery workers. A missing event runtime fails bootstrap
  without leaving detached module-owned recovery tasks running. An atomic
  per-runtime reservation prevents concurrent dispatcher startup from replacing
  its shutdown handle. The required-listener flag is set only after the
  dispatcher starts successfully; optional module recovery loops start only
  after that success, so a failed required dispatcher cannot leave those loops
  running. Product-media, paid-order-label, marketplace-financial and payment
  provider worker admission each uses its own atomic reservation, preventing
  concurrent composition from spawning and losing duplicate worker handles.
  Missing optional dependencies release the corresponding reservation for a
  later retry; already stopping hosts do not admit new recovery workers.
  These are **process-local** startup fences, not cross-replica singleton
  leases or a replacement for owner-level idempotency and durable recovery.
  Concurrent module-dispatcher callers now distinguish a **published, live**
  dispatcher plus its required-listener flag from an in-flight initialization.
  Contention before publication returns an explicit error to the bootstrap
  caller rather than a false successful start, and an unexpectedly finished
  dispatcher is not reported as healthy. Dispatcher and dependent paid-order
  label, marketplace-financial and payment-event startup claims are managed
  by cancellation/unwind-safe RAII guards. A failed or panicking preparation
  releases its claim for retry; a published handle retains ownership for
  the process lifetime. This is not automatic restart after a worker exits.
- Event runtime construction completes fallible transport, projector, and relay
  configuration work before it adds tenant-generation or Redis-status listener
  tasks. The RBAC invalidation listener may already be started by early server
  initialization; it remains registered in the shared runtime and is drained if
  later event-runtime validation fails. The read-only check for pending Iggy
  delivery when resuming local Outbox can be interrupted by stop. After durable
  execution-policy admission returns, a stopped host does not start a transport.
  Final publication shares a registration gate with shutdown's Iggy take, even
  if the async startup barrier expired. An unpublished Iggy connector gets up
  to five seconds for compensating shutdown. Delivery profiles are unchanged.
  The shared Events initialization mutex now owns the preparation JoinHandle.
  Cancellation of a bootstrap waiter releases the mutex but not the admitted
  preparation task, so its connector setup, route admission and compensating
  shutdown can settle. A later initializer joins the existing task instead of
  opening another connector; a direct caller that cancels without requesting
  stop may leave a successfully published runtime available for reuse. Host
  shutdown closes admission and joins retained preparation under the shared
  startup-publication deadline. Timeout or abnormal task exit is reported as
  an incomplete drain; a timed-out task remains owned and final publication
  still checks stop. This does not guarantee cleanup after forced process
  termination, panic inside a connector, or a failed compensating close.
  Focused retained-preparation regressions are authored, not executed.
  The host startup registration's compensating close now returns its actual
  result to a shared bounded cleanup helper. Close errors and timeouts after
  connector construction record monotonic runtime shutdown failure evidence
  and close worker admission, which also makes readiness unhealthy. This
  includes stop immediately after opening, journal route refusal and later
  event registration rollback. A successful close does not stop an otherwise
  retryable initializer. The original startup error remains primary;
  subsequent shutdown calls cannot report clean completion after an
  unconfirmed close. Constructor-internal cleanup remains the connector
  owner's contract. Two focused cleanup regressions are authored, not executed.
- The HTTP server bootstrap is serialized per `ServerRuntimeContext` and shares
  its initialization fence with shutdown. Shutdown signals workers first, then
  gives bootstrap and direct worker initializers one shared five-second
  startup-publication deadline before taking the drain snapshot. If that
  barrier expires, shutdown continues through each worker's stop/admission
  fence instead of waiting indefinitely. The active-manifest read, storage and
  tenant-cache preparation, Alloy executor construction, and product/profile
  deployment-provider connects are stop-interruptible before publication.
  Manifest-managed OAuth synchronization is allowed to finish its database
  work and then rechecks stop before starting further workers. Module-work registration cancels its unpublished
  scheduler preparation when stop wins, so a late callback cannot publish a
  new scheduler. `connect_runtime_workers_with_runtime` can also be called
  directly, without this router-bootstrap mutex. Its separate
  artifact/runtime-worker startup mutex participates in the same bounded
  barrier and is released *before* concurrent task drains, preventing a lock
  cycle with artifact maintenance's own shutdown drain. New startup calls
  recheck the signaled stop channel before task admission. These are
  process-local publication protections, not a process-crash shutdown
  guarantee.
- The opt-in Product Index, Social Graph Index, and Forum Search contract
  consumers become required readiness workers when their starter elects them,
  before dependency preparation or task publication. Their durable broker
  offsets remain uncommitted on terminal delivery failure; missing and exited
  elected tasks keep readiness unhealthy.
- Forum Search inbox reconciliation (when its source and PostgreSQL backend
  support it) and opted-in Notification outbox-intake, fanout, and candidate
  workers publish the same monotonic requirement independently of their
  handles. Enabled fanout without a materialized source and enabled candidate
  without required relation ports remain unready rather than appearing disabled.
  Requirement decisions survive missing, cancelled, or drained task handles;
  a fresh runtime is needed to change the composition decision.
- The [Forum Search adapter](../src/services/forum_search_owner_revision.rs)
  converts Search port UUIDs to `StorageScope` for revision reads and head
  cursors. The offline settlement scan verifies the exact root event for each
  binding under the existing Forum and Search locks.
- SEO bulk, sitemap, and index-repair readiness and Prometheus use the same
  inventory and a single observation of their shared task. Disabled or
  noncompiled SEO legs retain disabled metrics and noncritical readiness
  entries. Finite Product Search channel repair is not classified as a
  permanent worker merely because its task has completed.
- Notification Outbox intake advances a bounded owner-provided chronological
  keyset cursor after successful selection, even if every selected event fails.
  A selection error preserves the cursor; end-of-scan wraps to pending work.
  Failed envelopes remain unacknowledged, and restart begins at the oldest
  pending row. Regression source authored, unrun.
- Notification candidate, fanout, Outbox intake, Forum Search inbox,
  Forum Search contract, Product Index refresh and Social Graph Index worker
  startup have distinct process-local atomic lifecycle claims in
  `ServerRuntimeContext`. A second caller cannot spawn a duplicate worker,
  overwrite the only shutdown `JoinHandle`, open a duplicate Iggy consumer
  group, or run concurrent Outbox registration/backfill while the first
  startup is still in progress. A contending starter sees a retryable
  startup-in-progress error, never a false `Ok` while no worker exists yet;
  a caller that observes the already-published worker handle succeeds
  idempotently. Claims are released on preparation error and async cancellation,
  and retained after successful handle publication. All seven starters check
  the shared stop signal before publishing a worker. This is an
  in-process guarantee, not distributed leader election; durable queue
  ownership/receipt correctness remains with the Outbox, Search, Index,
  and Notifications domain workers. A previously published live handle no
  longer makes repeated startup appear successful after the shared shutdown
  signal is set; the handle stays registered for draining.
- Tenant cache-generation recovery also invalidates the entire
  `ModuleEffectivePolicyCache` when its durable generation advances or an
  unverified generation is first observed. The local/Redis/periodic listener
  paths now serialize checkpoint and cache effects; an in-order event
  acknowledges only after its local policy and backend invalidations.
  Missed Pub/Sub generations are not reduced to the single tenant key of
  a later event; unexpected key formats conservatively evict all cached
  policies rather than acknowledging an ineffective invalidation.
  The canonical `*` key retains its intended global-invalidation
  meaning; a nil UUID is not accepted as a tenant identity.
  The root event-delivery gate also synchronously fences the process-local
  effective-policy cache before checking listener readiness and before
  downstream delivery. The Pages cache handler runs before that readiness
  check as well. Bounded event-ID dedupe prevents outbox retries from
  repeatedly advancing the same local cache generation. This is a
  per-process ordering guarantee only; other instances still converge
  through the durable generation record.
- The event runtime composes the cache-generation, local cache gate, and
  artifact projection chain in `with_delivery_effects`. Local `outbox`
  runs that chain inside the relay target. Both `iggy` and `outbox_iggy`
  run it inside their acknowledged module consumer, not in the broker publisher.
  The source guards check that all three routes retain the shared chain and that
  SQL appends remain separate from delivery. The relay starts after the saved
  Iggy transition and all topic cursors are admitted. The
  `iggy_module_delivery` worker appears separately in runtime readiness.
  The Iggy connection account must be able to publish, read each delivery
  topic, and create and use persistent consumer groups and offsets.
  Drain and stop old publishers before the first controlled start. Normal
  restarts preserve the group's committed progress. Drain the group's
  outstanding effects before switching to local delivery or changing the
  broker route. A new broker route has its own persistent group.
- Background-worker hosts check pending Outbox route bindings during event
  runtime initialization. An incompatible checkpoint blocks startup and names
  the event and previous route. API-only hosts do not start the relay.
- Tenant locale generation recovery now serializes local invalidation
  messages, Redis Pub/Sub delivery and periodic reconciliation under one
  per-listener asynchronous transition gate. The shared generation tracker
  and readiness bit cannot be updated by interleaved older recovery results.
  Cloned listener task owners reuse the same gate; this is process-local and
  does not replace durable namespace generation checks.
  Locale cache hits and coalesced owner-policy loads recheck the original
  process-local tenant generation after awaited reads. Invalidated results
  are discarded and retried at most three times; sustained generation churn
  returns an error instead of admitting obsolete locale policy. Exhausted
  local version counters retain the uncached owner-read path. This fences
  observed local invalidations, not yet-undelivered cross-instance changes.
  A registered but unready locale generation listener now disables cache
  reads and fills, using the existing owner-policy port directly. Cached
  reads and coalesced fills recheck listener readiness after I/O; direct
  owner reads also retry on observed local version changes. Standalone
  contexts without a listener retain their existing local-cache contract.
  This is an observation fence, not a synchronous cross-replica freshness
  guarantee; focused failure and recovery regressions are unrun.
  Listener supervisors can report failure outside the async transition gate.
  In Redis-configured mode, locale generation trust expires 35 seconds
  after the start of the most recent successful observation (30-second
  reconciliation cadence plus five seconds of I/O allowance). A live but
  stalled listener cannot keep admitting cached locale snapshots beyond
  that window. Existing middleware bypasses the cache and reads the owner;
  successful recovery clears the old local entries before restoring trust.
  Memory-only deployments retain event-driven readiness without an artificial
  remote verification deadline.
  Locale and Channel now use one host-owned bounded tenant-version fence
  implementation, with independent instances per cache. Tokens are local
  admission evidence, not distributed namespace generations. Rotation,
  bounded registry eviction and exhaustion remain fail-closed; value storage,
  coalescing, TTLs and durable invalidation contracts are unchanged.
  A shared-fence isolation and exhaustion regression is authored, not run.
  Locale uses CacheService managed snapshots with a 60-second TTL
  and 8 MiB weight budget. Channel retains the Cache module's LocalCache
  API with 60-second positive and 10-second negative TTLs and a 16 MiB
  weight budget. Both require owner tokens and readiness checks in
  addition to physical eviction.
  Marketplace registry catalog and module detail caches now also use
  LocalCache, preserving provider isolation, weighted capacity, single-flight
  loads, positive/negative TTL policy and existing failure semantics.
  The production and test detail constructors share the same factory.
  Flex field-definition and RBAC permission snapshot storage also use
  LocalCache. Flex retains synchronous generation rotation and clear,
  a 30-second TTL and a 16 MiB weight budget. RBAC retains its 60-second
  TTL, 16 MiB weight budget, process-wide epoch stripes, typed owner
  revision checks and request-scope invalidation. Storage migration does
  not change either owner's authority or distributed recovery contract.
  Focused mode/freshness and local-cache regressions are authored,
  not executed.
  A monotonic failure epoch now fences readiness publication from older
  in-flight observations. Recovering trust clears every local locale cache
  generation even when the durable generation is unchanged or the successful
  observation is a duplicate or tenant-specific notification. This prevents
  re-admission of entries held before known failure. Epoch exhaustion fails
  closed. Focused failure-epoch and same-generation recovery regressions
  are authored, not executed.
- Channel, RBAC, tenant routing and tenant locale invalidation listener
  replacements retain aborted but unjoined tasks under their existing
  runtime-local startup mutex. An initializer cancelled while joining a
  retired listener leaves its unconsumed JoinHandles available to a
  subsequent initializer or shutdown. The shutdown snapshot takes both
  retired and current tasks, and the shared join helper removes a handle
  only after consuming its result. This covers cancellation of replacement,
  not hard process termination or an unresponsive task past the shutdown
  grace. Three focused regression functions are authored, not executed.
- The global Event DLQ physical duplicate-alert scanner and identifier-free
  telemetry companion share a shutdown-aware registration lock. Their
  `shared_contains` / `shared_insert` race could spawn duplicate tasks,
  overwrite the only shutdown `JoinHandle`, or publish a new task after the
  shutdown snapshot. Repeated startup of a terminated task now emits a stable
  error diagnostic and retains the old handle for shutdown accounting; modes
  without tasks (`Disabled`, `Unavailable`, `NotApplicableOutbox`) remain
  idempotent and do not impede event delivery. The scanner's read-only
  connect and scan futures are now supervised by the shared stop-watch
  helper, so stalled broker I/O does not delay graceful shutdown. The
  publisher remains outside the cancelled loop and clears its evaluation
  on exit. No broker acknowledgements or persisted offsets are involved.
- Social Graph Index position and poison-receipt observers have independent
  single-owner startup reservations and a shared admission lock that the
  shutdown drain also acquires before snapshotting observer JoinHandles.
  Concurrent direct/bootstrap callers cannot spawn duplicate observers,
  publish after shutdown's snapshot, or overwrite their only shutdown handle.
  A retained handle whose task exited is an explicit repeated-start failure,
  not a false `Ok(())`; a contending caller receives an in-progress error
  until publication. Both observers reject startup after shutdown begins,
  and optional invalid poll configuration still leaves projection active.
- Events closes specialized cursors if shutdown arrives during the final
  post-open route/generation verification. An invalid route remains a startup
  failure even during stop; if closing the refused cursor also fails, the
  close-error classification retains both diagnostics for host shutdown
  accounting. Required Outbox relay readiness and startup are derived from
  the admitted profile; missing relay configuration for Outbox or the
  historical drain, or an unexpected relay in standalone Iggy, fails before
  delivery workers start. Focused source regressions are unrun.
- Product Index refresh, Social Graph Index and Forum Search typed broker
  consumers check shutdown again **after** broker receive completes but before
  invoking projection, semantic decode handling or poison DLQ publication.
  `tokio::select!` can choose a delivery when the stop signal becomes ready at
  the same time; the recheck prevents a new durable effect from being admitted.
  A delivery returned during shutdown is not acknowledged, so its persistent
  broker offset remains available for redelivery after restart.
  All three consumers also use the common stop-aware retry/idle wait: a
  ready timer, a previously observed stop, or a closed watch cannot admit
  another attempt. The Comments audit handoff, auth retention, remote
  executor reaper and SEO phase boundaries likewise reject closed watches
  before starting new work. Already-admitted owner operations retain their
  existing completion/acknowledgement semantics. Source regressions unrun.
- Social Graph Index and Forum Search poison DLQ publishers treat an external
  send error as **ambiguous**: the broker may already have accepted it.
  The workers retain the durable `publishing` receipt and leave the source
  offset uncommitted. Connector receipt storage prohibits automatic reclaim
  of a `publishing` receipt after its lease expires, reporting
  `ReconciliationRequired`. Redelivery of a previously confirmed `published`
  result can acknowledge its source without a second DLQ send. A late
  confirmation from the original claim owner can still mark it published.
  Unresolved sends after a crash require an explicit, evidence-based operator
  reconciliation; this patch does not supply a recovery API or guarantee
  exactly-once broker effects. The stable Iggy message ID alone is not proof
  of suppression of all duplicates.
- The Comments schedule audit source-retry handoff checks the shared stop
  signal before **each** expired-attempt dead-letter transition and each new
  claim, not only at the outer polling boundary. Exhausted claims left by a
  crash are now swept in bounded pages (up to the configured
  `max_claims_per_cycle` per cycle, independently of the claim budget), rather
  than one row per idle poll. A full sweep schedules an immediate bounded
  follow-up cycle; failed sweeps retain the configured error backoff. An
  already acquired claim completes its canonical outbox transaction and
  failure-state update before the next shutdown check; receipt identity,
  lease expiry, and PostgreSQL row fences remain authoritative. Both public
  and worker-specific failure transitions now require an unexpired matching
  claim token and attempt, so an expired worker cannot reschedule a row
  merely because no replacement has claimed it yet.
  The direct Comments audit handoff claim/publish helpers now require the
  caller's bounded `max_attempts` and use the same retry-ready SQL as the
  worker; a deferred or source-dead-letter record cannot be claimed via the
  former unrestricted shortcut. Publication additionally checks the dead-letter
  fence in its row lock and final CAS, so manual recovery must requeue the
  source row through its audited recovery API before a new publication attempt.
- Notification candidate and fanout workers recheck shutdown **after**
  asynchronous tenant capability/policy evaluation (including deferrals),
  immediately before starting their next candidate processing, source
  materialization or fanout job. A policy lookup begun before shutdown is not
  permission to admit a new durable effect afterward.
- Marketplace financial recovery runs provider-reversal adaptation, reversal
  event reconciliation and paid-order event reconciliation in that order.
  During cooperative shutdown it finishes the currently running durable
  operation but **does not start a subsequent phase** after the stop signal
  becomes visible; the next startup resumes outstanding durable work.
  Individual operations can still block until their own completion or the
  bounded host shutdown deadline.
- Notification intake registers its supported event types in the Outbox-owned
  consumer ledger before runtime retention starts. Accepted receipts and
  permanent rejections acknowledge the original event in the same transaction;
  unacknowledged events remain retained through intake outages. Registration is
  durable, so disabling the worker does not release an existing retention hold.
  Its initial legacy-receipt backfill checks the host stop signal before every
  page and receipt and aborts startup if shutdown begins; already acknowledged
  receipts are safe for replay during a later startup. In-flight DB operations
  still run to completion before the next stop check.
- Auth retention cleanup delegates to the Auth owner and stays transactional
  across all artifact tables. A bounded host/application DB clock observation
  before deletion and before commit is mandatory; the sweep uses a fixed
  conservative cutoff and rolls back on time uncertainty. Expired pending
  email-change requests are deleted on the daily sweep across all tenants,
  even without a subsequent email-change attempt. A two-second clock margin
  delays edge-of-expiry cleanup; live challenges are preserved, and committed
  counts are included in worker diagnostics. The session-only CLI uses the
  same 30-day retention horizon. OAuth credential mutations and common
  access extraction share the same application-clock latch and fresh DB
  corroboration; the independent JWT authority is not used as the application
  database's time source. Source assumes one trusted primary per process.
  A successful run keeps its daily cadence; a failed purge retries after
  15 minutes instead of deferring every affected cleanup for another full day.
  The failure log is a fixed machine code, not a raw database error.
- Product Index refresh consumer startup returns a typed server error if
  module runtime extensions were not published; a partial bootstrap no longer
  panics before its durable consumer group is opened.
- Outbox retention keeps its configured successful sweep cadence and the
  50-ms bounded follow-up for a full batch. A database failure now retries
  after at most 60 seconds, rather than inheriting a potentially daily
  successful-poll delay. The existing failure counter remains observable.
- Outbox relay polling, claim leases, retry backoff, and outbox-retention
  polling are each capped at one day. Relay batches are capped at 10,000 events,
  in-flight delivery concurrency at 128, and in-memory event channel capacity
  at 65,536. Invalid relay/retention resource or timing configuration fails
  validation instead of delaying recovery for unbounded periods, wrapping retry
  delays, or allowing unbounded allocation.
- App runtime rate-limit bootstrap and shared limiter registration use `ServerRuntimeContext`.
  In-memory fixed-window counters sample time inside the serialized per-key update;
  a request delayed behind another cannot apply an obsolete window timestamp.
  Exactly at a window deadline, its counter restarts rather than extending the
  previous window by one tick.
- Built-in password-reset and verification email sends register active Tokio
  tasks in a single host-runtime registry, independent of HTTP callers retaining
  their JoinHandles. Host shutdown closes email admission, waits for accepted
  sends for up to five seconds, then aborts and observes remaining tasks within
  another bounded second. Panics during future construction and delivery are
  caught and logged without exposing credentials. Concurrent SMTP sender
  initialization preserves the first shared connection pool. Skipped sends on
  shutdown are counted as skipped deliveries; templates match the full locale
  language subtag rather than an arbitrary `ru` prefix. This improves graceful
  shutdown **only**: email delivery remains best-effort, without a durable
  queue, retry lease, or crash recovery. Credential-bearing sends independently
  admit application time after account/challenge reads; JWTs are reverified
  after the final durable clock wait, before sender invocation,
  and opaque email changes retain their committed deadline. Rejected dispatches
  count as skipped, not delivered. Old-mailbox notifications remain independent.
  Dispatch re-reads the account's exact recovery identity, checks reset's MAC,
  skips already-verified accounts, and reads the exact pending email-change
  challenge and owner together. State changes after that read and sender/network
  latency can still make a link stale; confirmation remains authoritative.
  Source regressions unrun.
- `host::run` owns YAML configuration loading, database connection and bounded worker shutdown for the pure Axum executable, including ordinary startup and bind failures; `services::server_bootstrap` owns startup validation, default-superadmin initialization, runtime/worker setup and router composition. If the host lifecycle future is cancelled or unwinds, its drop guard closes HTTP/WebSocket and worker admission synchronously, then schedules the drain on the active Tokio runtime; normal completion awaits the bounded drain. The optional Comments TCP listener and schedule-audit handoff worker use cancellation-safe startup reservations, reject a concurrent in-flight start rather than reporting false success, recheck shutdown before task admission, and do not treat an already-exited task as live. Rate-limit cleanup tasks, the optional Comments TCP listener and schedule-audit handoff worker, DLQ duplicate-alert tasks, Product channel/index workers, Social Graph Index worker/observers, Tenant cache/locale-generation listeners, Cache Redis and field-definition cache tasks, SEO redirect reconciliation, Channel/RBAC invalidation listeners, the RBAC generation watchdog, the Event forwarder, and both Forum Search workers are owned and joined/aborted by that drain. HTTP installer jobs are also held in a runtime-owned `JoinSet` and drained
before the event forwarder. The Outbox relay supervisor directly owns and gracefully drains its admitted pass before the host's bounded forced-abort fallback. This cannot guarantee cleanup after process abort/runtime destruction, and lower-level bootstrap callers still own their shutdown lifecycle.
- Payment provider-event recovery checks host shutdown before each individual event claim, including after listing a tenant's retryable rows. The current admitted recovery finishes its journal transition; unadmitted rows are left for a subsequent sweep. The Event forwarder treats a closed or already-observed drain signal as terminal without restarting, while still draining its accepted queue. Source regressions authored, unrun.
- Database selection is explicit: `DATABASE_URL` overrides `database.uri`; otherwise the configured URI is used as-is. The host never switches a PostgreSQL URI to SQLite based on its hostname. Configure `sqlite://...` directly when SQLite is intended.
- Default SuperAdmin provisioning runs only in `Full`, `Api`, and `AdminSsr` host modes that own administrative authentication surfaces. `StorefrontSsr`, `Worker`, and `RegistryOnly` replicas do not perform this privileged auth-state mutation.
- Background-worker hosts require initialized durable storage before startup because module artifact maintenance is a required worker; missing storage fails bootstrap instead of leaving readiness green with required garbage collection disabled. The optional admission-reverification leg may be omitted only by leaving `RUSTOK_MODULE_MAINTENANCE_VERIFICATION_ENDPOINT` unset. Once the endpoint is configured, invalid endpoint, mTLS, actor, or policy-revision settings abort worker bootstrap with a typed startup error instead of silently disabling admission reverification. A temporarily unreachable verifier remains a retryable per-pass runtime failure.
- Tenant cache invalidation helpers return a typed `Result`; callers must handle generation rotation/publication failures rather than treating a logged warning as successful invalidation.
- Auth-middleware early rejections use the shared JSON error envelope (with internal details redacted), and server-side request-budget expiry maps to HTTP `504` with the canonical JSON timeout error.
- Build-time runtime-extension wiring reads the canonical `[crate].entry_type` manifest field and fails when an extension omits it; it does not infer Rust types by scanning source text.
- Auth host configuration parsing is fail-closed: malformed `settings.auth` input is returned as a startup error rather than being silently replaced by default auth overrides.
- GraphQL/native password-reset requests keep the public result generic when token/email/URL preparation fails after an account lookup, so mail/configuration failures cannot disclose account existence.
- Password-reset and email-verification confirmation retain the signed JWT expiry and recheck it after acquiring the tenant-scoped user mutation lock. Hashing or lock waits cannot extend a recovery token's lifetime. Email-change confirmation also checks its persisted deadline after the mailbox availability lookup, before changing the address. Already-admitted transactional operations retain their existing atomic completion behavior. Source regressions authored, unrun.
- Auth lifecycle provider internal failures are logged on the server and exposed to lifecycle transports only as the stable `Auth lifecycle operation failed` error; database/provider diagnostic strings are not sent through GraphQL error messages.
- Invite revocation checks live active actor and module-filtered users:manage under actor/invite/module/ordered role fences even on terminal retries; no live issuer or destination required. The transactional ledger and outbox remain atomic. Source regression unrun.
- Admin custom-role creation checks active actor and current module-filtered grants under ordered policy/role fences, independently of the request ceiling, and assigns only the final role. Built-in provisioning retains its previous authority contract. Admin-created accounts and first-run SuperAdmin bootstrap publish `UserAccountRegistered` in the same transaction as account and role writes. Source regressions authored, unrun.
- User administration uses a transaction-scoped user lock fence; SQLite rereads the row after its write fence, custom-field writes reject stale metadata snapshots, OAuth admin reads are bounded to `1..=100`, and committed user mutations build their response projection before commit so post-commit RBAC reads cannot turn a successful mutation into a client-visible failure.
- When token issuance succeeds but the provider cannot build the token-response projection, the freshly issued session is compensated by revocation using the signed access-token session claim; the token bundle is never returned to the caller.
  Alloy runtime bootstrap also registers `SharedAlloyRuntime` via `ServerRuntimeContext` from an explicit DB handle,
  and Alloy GraphQL receives this runtime as schema-owned data without a framework-global context.
- User complex fields and build progress subscription use schema-owned `DatabaseConnection`
  directly and do not depend on a framework-global host context.
- Host-owned `RootQuery` also does not extract a framework-global context: DB-only read paths use
  schema-owned `DatabaseConnection`, and marketplace/cache paths use `ServerRuntimeContext`.
- Build history and active-build GraphQL/native transports use the read-only
  host-composed `rustok_build::SharedBuildControl`; transports do not construct
  `BuildService` directly. The
  control returns typed framework-neutral `rustok-api` snapshots, so GraphQL
  only wraps canonical facts and does not map SeaORM models.
- The build progress WebSocket at `GET /ws/builds` authenticates its bearer
  credential and explicit host-global read authority (HostAuthority::Read).
  Tenant modules:read, modules:list, and modules:manage grants do not authorize
  this platform-wide stream. The bearer session/tenant lease is revalidated on
  a 30-second interval and before forwarding an event; authority lookup is
  bounded to five seconds and the remaining token lifetime. The host-authority
  context is captured at upgrade, so host-token rotation requires reconnecting
  existing sockets. An expiry
  deadline starts a bounded close; outbound writes are bounded by five seconds
  and the remaining token lifetime.
  Bearer-session or tenant-authority changes attempt a 4401 close; a blocked or
  disconnected peer may see only a dropped connection. The hub is an
  atomic process-local singleton, not a distributed or durable event stream.
- Effective-module-policy snapshots carry an owner-produced tenant/revision
  cache identity, but the server's `get_latest` path does not compare it to an
  independently read current owner revision. The cache returns only policy;
  callers needing policy with defaults use an uncached owner resolution, which
  passes the same manifest defaults into policy construction. The underlying
  database reads are not a single transactional snapshot. Local observed
  invalidations fence in-flight fills; missed or delayed events, database races
  and volatile executor inputs remain freshness gaps. TTL and process generation
  are not authorization guarantees, and dispatch checks do not cover earlier
  guard/RBAC decisions.
- Artifact binding dispatch now requires policy facts for the exact artifact
  release and installation, both at admission and at non-lifecycle runtime
  revalidation; a static module sharing its slug is not sufficient. The current
  server resolver builds a static-only policy, so artifact bindings using this
  resolver fail closed until an artifact-aware catalog and executor inputs are
  wired into the owner policy path. Node readiness and dispatch checks do not
  turn that static policy into artifact evidence. Lifecycle hooks have their
  separate lifecycle admission path.
- Production release admission, rollout, activation, recovery, and related
  events are owned by `rustok-modules`; build events contain build facts only.
- All of `apps/server/src/graphql/**`, including `RootMutation`, RBAC writer, and search rate limiter,
  accepts explicit runtime dependencies. `services/graphql_schema.rs` consumes only the
  boot-published `SharedHostRuntimeContext`, `SharedFieldDefinitionCache`, and lifecycle handles;
  it does not compose host providers or start cache workers.
- `services/host_runtime.rs` owns the single provider snapshot and explicit serving-only cache
  service initialization used by GraphQL and background module work.
- Events is the single platform delivery capability. `apps/server` composes the admitted
  Events profile, injects its regular and transactional publisher from `ServerRuntimeContext`,
  and supervises the selected route. Outbox and Iggy implement delivery behind Events;
  domain modules never choose a backend. See [event transport](./event-transport.md).
- GraphQL HTTP and WebSocket handlers extract `ServerRuntimeContext`/`ServerAuthRuntime` as Axum
  substate and do not pass framework context into request/connection data.
- GraphQL WebSocket transport requires explicit subprotocol negotiation, bounds frames/messages and its incoming queue, caps active operation ids (32, 128-byte ids; duplicate 4409, overflow 4429, invalid id 4400), and admits operations as the protocol engine consumes the queue rather than when the socket receives them. Slots are released on engine `complete` before the engine consumes subsequent input. The `graphql-transport-ws` surface suppresses the engine's completion response to an active client cancellation, while legacy `graphql-ws` forwards it. Messages already in flight before cancellation can still arrive; immediate ID reuse cannot disambiguate those messages. It revalidates the connection lease on a 30-second interval and before delivery, schedules closure at signed access-token expiry, bounds outbound writes to five seconds or the remaining token lifetime, fails closed with a 10-second `connection_init` wait (close code 4408) and a separate 15-second initialization-validation limit, and never logs the raw tenant slug from the initialization payload. Operation cancellation/id-reuse behavior depends on the locked GraphQL protocol engine's completion ordering and must be exercised by the protocol regression tests when upgrading it.

Both module-management workspaces expose a read-only Deployment panel for
platform operators. The `moduleDeployment` query reports the responding node's
published role and embedding flags independently of the existing active
composition's configured profile, admin and storefront entries. Separate frontend
apps are labeled according to the active configuration, even when the server also
embeds a storefront. The query does not initialize a missing
composition or check external hosts. Only HTTP(S) origins are exposed; URL paths,
parameters, credentials and private manifest data are omitted.

- Users REST handlers also extract `ServerRuntimeContext` and use `rustok_web::json_response`
  for JSON response formatting.
- Metrics handler and the entire metrics helper pipeline use `ServerRuntimeContext`; the mailer
  state is passed via a separate `ServerEmailRuntime`, and worker handles are read through a scoped shared API.
- `settings.rustok.features.oauth_enabled` is a real composition gate. When it is false the host does
  not mount `/api/oauth/*` or the OAuth discovery metadata, and OpenAPI prunes the OAuth paths. The
  default is fail-closed; deployments that expose an authorization server must opt in explicitly.
- OAuth discovery is served at the exact root paths `/.well-known/openid-configuration` and
  `/.well-known/oauth-authorization-server`. These host-wide metadata endpoints are public and
  intentionally bypass tenant resolution; tenant-scoped OAuth operations remain under `/api/oauth/*`.
- Auth retention purges expired OAuth authorization codes on the same 120-day outer window as OAuth
  token families, so a used code remains available as the replay anchor for the delegated lineage it
  issued while still bounding storage. Session, invite, token, and code cleanup now share one
  database transaction: a later deletion failure rolls back the earlier deletions, and the purge
  counts describe only a committed sweep.
- Health readiness/runtime handlers use the same runtime contracts for DB, settings, cache,
  event transport, rate limits, worker lifecycle, and email backend state; JSON response formatting
  goes through `rustok_web::json_response`.
- Channel and standalone Flex REST handlers receive `ServerRuntimeContext`; channel JSON response
  formatting goes through `rustok_web::json_response`, and Flex controller tests assemble the same
  neutral runtime fixture.
- Auth lifecycle root-event writes for self-service operations and invite acceptance resolve the registered runtime transactional transport instead of constructing private OutboxTransport instances. Event append failures propagate through the owner transaction and prevent commit; a source regression covers profile rollback with a registered failing transport. The administrative provider likewise receives its cache and transactional event bus from the same runtime at composition, so invite issuance/revocation, user updates/deactivation and RBAC contract writes cannot bypass the registered writer. Source regressions cover rollback of profile changes and invite revocation; unrun.
- Auth REST handlers extract a narrow `ServerAuthRuntime`; password reset and verification endpoints
  additionally receive `ServerEmailRuntime`. The controller receives explicit config, DB, and mailer
  dependencies, and JSON response formatting goes through `rustok_web::json_response`.
- Password recovery requests share one lifecycle service for REST and GraphQL/native. Account-dependent token, mailer and URL preparation failures keep the generic public response; inactive accounts do not receive unusable reset links. REST email-verification requests also mask account-dependent signing failures (including an unavailable JWT lease), while lookup and timing-mask failures still propagate. Source regression authored, unrun. Confirmation atomically compares the observed mailbox, tenant, active status and password hash before updating credentials and revoking sessions. Source regression authored; checks pending.
- Module guard and server channel contract are typed through `ServerRuntimeContext`; no
  framework-global application context is a request/channel contract for server-owned runtime paths.
- OAuth discovery metadata also uses `ServerAuthRuntime` as the single source of auth config.
- OAuth REST token, authorize/consent, browser-session, and revoke handlers extract `ServerAuthRuntime`
  or `ServerRuntimeContext`; host-wide context does not participate in OAuth request state.
- Optional JWT hot reload uses one trusted complete versioned file (`RUSTOK_JWT_KEYRING_FILE`). Startup and reload share production policy validation; all host AuthConfig clones share the published keys. The host supervisor polls and renews the cluster JWT lease every two seconds through bootstrap and serving. Durable generation and lifetime identity admission precede publication; compatible staged generations can overlap using exact registered replica grants, while incompatible changes use the lease drain. Expired local leases fail the critical readiness check; emergency revocation via the trusted Auth CLI changes the authenticated ledger and fences affected local JWT runtimes on renewal independently of the mounted file. See [Auth owner contract](../../../crates/modules/rustok-auth/docs/README.md#cluster-jwt-lease-and-drain-barrier). Source regressions unrun.
- Auth derives separate host MAC keys for OAuth CSRF and password reset via HKDF-SHA256 and uses library HMAC-SHA256. The unversioned canonical consent and reset proof encodings invalidate outstanding previous forms/links; JWT signing, durable authority MACs and session storage are unchanged. See [canonical Auth MAC proofs](../../../DECISIONS/2026-11-25-canonical-auth-mac-proofs.md). Deploy host instances together. Source regressions unrun.
- Server host-policy, runtime-context, OAuth confirmation and extractor regressions now construct complete RSA fixtures. Each extractor runtime uses its own keyring and signs with that exact runtime configuration; independent stores must not share generated private keys. Source regressions unrun. The executable still has its pre-cutover static/default startup path; mandatory complete file provisioning is pending coordinated deployment and CI updates.
- OAuth browser confirmation MAC binds the current direct session and bounds the expiry. JWT validation rejects future or inconsistent issuance times and future `nbf`; duration conversion is checked. RS256 configuration still requires a strong symmetric secret for host MACs. Source regressions unrun.
- OAuth RFC 7009 revocation revalidates the authenticated client snapshot (identity, active state, app type, and secret hash) under the app mutation lock before looking up any token. Unknown tokens still succeed for authenticated clients. Source regression unrun.
- OAuth authorization locks app, subject and direct session in that order, rechecks email policy and credential expiry, and commits browser approval and code issuance together. A stale session cannot grant consent or issue codes. Redirect registration and authorization admission reject callback query names reserved for OAuth responses (`code`, `state`, `error`, `error_description`, `error_uri`), including percent-encoded names. Legacy conflicting callbacks must be corrected before issuing new codes; unrelated query parameters are preserved. Source regressions unrun.
- OAuth refresh-family resolution rejects nil family IDs, non-root references, mismatched authorization-code lineage, roots newer than their descendants, and future family creation timestamps. Legacy NULL root references remain valid. Both initial resolution and the locked rotation path use the same checks; rejected families are not consumed. Focused source regressions are authored, unrun.
- OAuth consent re-grant invalidates pending codes for that app, tenant and subject in the same transaction. Both standalone consent and browser approval reserve exact live tokens, unused codes and active consents in the shared PostgreSQL NOWAIT order before any write; contention aborts the transaction with a typed database error. SQLite retains writer serialization. PostgreSQL writer regressions unrun. Code exchange rejects a newer consent epoch and rechecks the refresh grant if a refresh credential was prepared. OAuth replay grace uses the exact elapsed duration and rejects future timestamps. Source regressions unrun.
- The common credential extractor rechecks both signed access-token expiry and
  the observed durable credential deadline after asynchronous database and policy
  resolution for every principal kind. For direct users the durable deadline is
  the earlier of sliding session expiry and its absolute cap; for OAuth users
  and services it is the registered access row expiry. Either expiring during
  authentication rejects the request before admission; this is not a deadline
  for already-admitted HTTP operations. The standalone request extractor also
  rejects duplicate Authorization headers, even when the optional auth middleware
  is absent. Focused source regressions are authored, unrun.
- OAuth access JWTs are registered credentials: issuance writes a `token_kind = access`
  row whose id is the JWT `jti`, and the extractor requires that row to be active,
  hash-bound, client/tenant/grant-scoped, subject-bound, and equal to the exact
  issued scope array in the JWT. Both issuance paths persist the same ordered
  array that is signed; malformed or mismatched registration scopes fail closed.
  A malformed application scope policy is rejected even for an empty-scope
  access JWT. Service permission resolution and token issuance distinguish
  invalid persisted permission JSON from a valid empty policy. Regressions
  authored, unrun. RFC 7009, app/consent
  revocation, credential change, code replay, and refresh reuse revoke the whole
  family, so an already-issued access JWT is fenced before its signed TTL. Delegated
  rows also capture the consent epoch (`consent_granted_at`); a consent revoke/re-grant
  cannot resurrect older tokens. Code exchange locks the active app and delegated
  subject in the persistence transaction, then rechecks the authenticated client
  identity, app type, active state and client-secret hash,
  authorization-code grant, current scopes, registered redirect URI, subject status,
  and password-change epoch before consuming the code. Refresh rotation similarly
  locks the app and subject and rechecks the same client authentication snapshot, refresh grant,
  current scopes, subject status, password-change epoch and the original
  refresh-family absolute deadline before consuming the refresh token. The
  family root is resolved again inside the transaction, so waiting for app or
  subject locks cannot extend the lifetime of the lineage.
  Client-credentials issuance locks and rechecks its app before
  persisting the access row. The OAuth authorization-code **creation**
  service independently reserves the same app-then-user mutation fences,
  revalidates active app/subject, authorization-code grant, registered redirect,
  scope ceiling and (for third-party clients) active scope-covering consent,
  then inserts the pending code and commits in that transaction. Browser,
  consent-form and JSON authorization paths share this service; their earlier
  presentation/consent checks are only preflight decisions. This prevents a
  code from being inserted after a competing app/consent revocation already
  invalidated the then-pending codes. App, consent, password, and user-status
  revocation also invalidate outstanding authorization codes, preventing
  pending credentials from surviving a later reactivation. When an
  authoritative issuance check rejects a stale HTTP preflight, the
  controller returns a redacted `invalid_client`, `invalid_request` or
  `access_denied` protocol error instead of incorrectly reporting a
  persistence failure; unexpected database failures remain `server_error`.
  OAuth refresh-token **reuse** handling performs an advisory preflight lookup
  without locking the app for random unknown tokens, then locks the tenant-scoped
  app and re-reads the revoked token under that lock before any live-family
  revocation. The checked replay timestamp and family update share a transaction
  and use the same app-first mutation fence as refresh issuance; failures propagate
  instead of reporting a successful revocation. No-op/grace checks explicitly
  release the transaction. An already-used authorization code similarly revokes
  its scoped access/refresh lineage in an app-locked transaction and commits
  before returning `invalid_grant`. These guarantees depend on cooperating
  writers using the canonical app-row lock, not on distributed process leases.
- Access-token authentication resolves active OAuth applications through a security-only lookup that does
  not hydrate tenant locale or presentation translations; authentication must not depend on
  `oauth_app_translations`.
- Manifest synchronization for managed OAuth apps acquires an exclusive tenant-row lock and reconciles
  app upserts, translations, orphan deactivation, token revocation, consent revocation, and pending-code
  invalidation in one transaction per tenant. Existing app rows are also locked through the same mutation
  fence used by token issuance and consent before their security-sensitive configuration changes.
  Reactivation also revokes dependent credentials left live by older versions. The all-tenants bootstrap
  sweep is sequential and does not provide one global cross-tenant transaction.
- OAuth client-secret rotation performs a tenant-scoped, permission-checked
  preflight **without** holding a SQL transaction while generating and Argon2-
  hashing the replacement secret. The commit phase locks the current app row,
  repeats the permission and rotation-admission checks, and rejects a prepared
  rotation with a typed conflict when another operation has already changed
  the secret hash. Thus
  expensive hashing does not hold an app mutation lock, and simultaneous
  rotations from the same original secret cannot both report success while
  one silently invalidates the other. A stale preparation must be retried;
  rotation still does not by itself imply delivery or credential revocation.
- Manual OAuth app configuration edits and explicit app revocation now acquire the
  same tenant-scoped app mutation row fence as token issuance/consent and manifest
  reconciliation before testing whether an app can still be changed manually.
  The edit keeps validation, base-row mutation, presentation translations and
  their change records inside one transaction; revocation deactivates the app
  and revokes its active access/refresh tokens, user consents and pending
  authorization codes in one transaction. A concurrent manifest ownership
  transfer cannot slip between a stale manual-edit/revoke permission check and
  the subsequent write. The SQLite branch reserves the write lock before its
  first security-state read; PostgreSQL/MySQL use FOR UPDATE.
- RFC 7009 family revocation takes the app lock before looking up and updating
  the token family, sharing the token-issuance/refresh lock order. This prevents
  a new refresh successor being issued after a stale revocation read. Repeated
  revocations preserve the first `revoked_at` timestamp of every family member;
  unknown scoped tokens retain the standard success response.
- OAuth secret rotation's database CAS additionally checks that the app still
  belongs to a type permitted to rotate credentials. A concurrent configuration
  change to an embedded/unsupported app type cannot cause a stale preflight
  to install a secret; the caller receives the existing retryable conflict.
- OAuth grant admission uses the exact persisted `grant_types` set. Manifest-managed first-party admin/storefront
  applications declare `authorization_code`, `refresh_token`, and `client_credentials` explicitly; the auth
  model does not expand `refresh_token` implicitly for auto-created applications. Third-party web redirect
  URIs require HTTPS; mobile clients may use HTTP only on loopback and may use reverse-domain private-use
  schemes. First-party managed apps may use loopback HTTP only when their configured public URL is itself
  loopback HTTP, keeping local development separate from production web-client policy.
- The OAuth token endpoint resolves clients through the security-only OAuth app lookup, so token issuance does
  not depend on tenant locale or `oauth_app_translations` presentation data.
- OAuth token and revocation requests support RFC 6749 `client_secret_basic` as well as the existing
  `client_secret_post` compatibility path. The server Base64-decodes the Basic payload, then
  form-url-decodes each credential component; mixed methods and ambiguous Authorization headers are
  rejected. Public first-party/mobile PKCE clients can revoke without a client secret, while service
  and configured confidential clients must authenticate with their secret. RFC 8414 discovery
  advertises `none`, `client_secret_post`, and `client_secret_basic` for both endpoints.
- Auth self-service endpoints (`/api/auth/me`, sessions, password change, profile, and history) require
  the typed `AuthPrincipalKind::DirectUser` principal. Delegated OAuth user principals are valid for
  delegated OAuth/storefront flows but do not inherit the direct-session self-service contract.
- Password-reset and email-verification request endpoints keep their public response generic even when
  email transport setup or URL preparation fails for an existing account; delivery/preparation failures
  are server-observable but must not become account-enumeration signals.
- OAuth browser-session and consent flows use the same case-insensitive Bearer authentication scheme
  parsing as the HTTP authentication boundary; the browser-session helper requires exactly one Bearer
  token and does not silently accept Basic or multi-token authorization values.
  Repeated `Authorization` fields are rejected. When an `Authorization` header is present but
  malformed, consent does not fall back to a cookie from a different principal. OAuth browser
  cookies are read across all Cookie fields and duplicate `rustok_oauth_browser_session` names
  fail closed instead of using an order-dependent token. OAuth browser
  authorization and consent revalidate an explicit bearer against its original
  HTTP admission instead of resolving a second credential/grant snapshot.
  Only the dedicated ambient OAuth browser-cookie path can establish fresh
  authority after anonymous middleware admission.
- Marketplace registry/governance REST handlers extract `ServerRuntimeContext`; catalog projection,
  artifact storage and remote executor policy are read through DB/settings/shared handles neutral runtime.
- Per-registry marketplace freshness is projected through
  `SharedModuleMarketplaceCatalog`, not directly from the server health
  aggregate. The operator-only GraphQL/native contract exposes stable logical
  registry identity, typed status, last success, and consecutive failures and
  omits deployment endpoints and remote error content.
- Swagger document filtering, installer persistence reads, admin DLQ, MCP management/remote tools
  and build WebSocket extract `ServerRuntimeContext`; DB/shared runtime semantics do not depend on a
  framework-global context. Optional module HTTP composition recognizes manifest-declared Axum routers:
  `rustok-blog` is merged from its `HostRuntimeContext` entrypoint.
- Channel runtime surface remains a thin transport around `rustok-channel`: `/api/channels/*` already covers bootstrap, channel CRUD-lite, policy-set/rule authoring endpoints and request-level `resolution_trace` diagnostics, while the resolution pipeline, REST/control-plane DTOs and rule-payload mapping helpers live in the module. Request-level `tenant`, `channel` and `locale` middleware receive `ServerRuntimeContext`, and auth context receives `ServerAuthRuntime`. For host resolution, the propagated `ChannelContext.target_type/target_value` identifies the concrete web-domain target that matched the effective host, while non-host resolution retains the channel's primary/first target representation. Invalid channel IDs, blank or oversized slug selectors, and conflicting duplicate HTTP selectors now return 400 before resolution; genuinely absent or valid-but-unmatched selectors retain the documented host/policy/default fallback order. Channel REST mutations invalidate the local cache immediately and publish the durable generation to other replicas; the five-second database reconciliation remains the recovery path if fan-out is unavailable.
- Module-owned event listeners are assembled from `ModuleRegistry` into a common `EventDispatcher`; `apps/server` no longer holds separate host-owned index/search/workflow listener paths.
- Server migrator is the backend composition root for module-owned schema: content-family modules (`blog`, `pages`, `comments`) and search must connect here via `crates/modules/rustok-*/src/migrations`, otherwise external Next/Leptos admin surfaces get a working route shell without the needed tables.
- Product/search title filtering helpers are not server-owned services: product translation
  search predicates stay in the owner/foundation commerce search contract, and
  `apps/server` must not reintroduce `services::product_search`.
- `apps/server` can run as a `full`, `registry_only`, `api`, `admin_ssr`,
  `storefront_ssr`, or `worker` host. API and SSR modes skip background
  workers; the worker mode completes normal runtime bootstrap and starts those
  workers while mounting the health/metrics HTTP surfaces plus the
  profile-independent registry remote-runner boundary when
  `runtime.registry.remote_executor.enabled` is true. `host_mode`
  does not replace a deployment profile or choose build artifacts. Artifact
  HTTP and command dispatch resolve the shared effective module policy before
  invoking a binding and fail closed for a disabled or denied module; they do
  not reconstruct tenant enablement from transport-local SQL.
- `settings.rustok.runtime.background_workers` governs only maintenance workers on top of the already published HTTP/GraphQL surface. In `development.yaml`, for standalone admin debug, `workflow_cron_enabled`, `seo_bulk_enabled`, `seo_sitemap_enabled`, and `seo_index_repair_enabled` are disabled so that maintenance loops do not saturate the local PostgreSQL pool; the production/default runtime keeps them enabled.
- The generic module-work host supplies artifact queues with an active-tenant
  enumerator from `rustok-tenant` and a server-composed CAS-backed Rhai/WASM
  executor before artifact registrations run. Enumeration reads bounded active-ID
  pages ordered by UUID, using the last returned ID as an exclusive cursor.
  Deletion of an earlier tenant cannot shift subsequent pages; there is no
  separate count or offset. This is not a snapshot or authorization decision:
  activation behind the cursor is picked up on the next sweep. Owner and host
  regression tests were authored but not executed. The runtime CAS is obtained from
  the same operation-scoped `ModuleControlPlane` as artifact capability,
  installation, audit, and sandbox-policy services, so the server does not
  create an independent artifact staging identity source. Executor registration
  records placement explicitly and rejects same-kind fallback registration.
  Artifact and Alloy Rhai now share one mTLS-authenticated
  `rustok-sandbox-worker` client after exact readiness and register only the
  `isolated_worker` placement; connection, attestation/cgroup readiness,
  protocol, cancellation, or worker failure has no in-process fallback. Core
  and Digital Case keep this client but do not compile the Rhai engine into
  the server; optional authoring/runtime owners may select the engine themselves.
  Wasmtime remains explicitly `in_process` under its accepted component-runtime
  threat model. The canonical Kubernetes renderer now supplies the
  digest-pinned gVisor/Kata, mTLS-probed, restricted-network worker profile;
  retained cluster enforcement and supervisor evidence remains open.
  The neutral Rhai bridge and WIT import both reach only `SandboxHost`;
  `platform.data`, `platform.data.objects`, `platform.secrets`, and
  `platform.mcp` are the composed sandbox capability routes. Object transfer is
  bounded and larger writes use resumable owner-owned uploads: every decoded
  base64 chunk is at most 44 KiB, durable private sessions verify ordering,
  final size, and SHA-256 before publication, and no call exposes a storage key,
  URL, bucket, or credential. The secret route returns only a logical reference
  and revision after an immediate exact installation, lifecycle, grant-revision,
  grant, and derived-scope recheck; secret values and resolver identities remain
  host-only. The MCP route maps only the stable `rustok` alias to the
  owner-defined read-only registry tools, derives an MCP service identity from
  the admitted artifact installation, reapplies the owner access policy, and
  requires redacted durable audit before invocation. It accepts no endpoint,
  token, credential, transport, or discovery input. All other unregistered
  capability names remain default-deny. Artifact HTTP is a separate host
  transport at `/api/artifacts/{installation_id}/{*path}` and artifact commands
  use `POST /api/artifacts/{installation_id}/commands/{binding_id}`. Host-rendered
  declarative actions/forms use only
  `POST /api/artifacts/{installation_id}/ui/contributions/{contribution_id}/execute`;
  that route resolves the contribution to its exact admitted Command binding
  before it joins the generic command execution path. Its companion
  `GET /api/artifacts/{installation_id}/ui/contributions` reads the effective
  locale only from server middleware, filters contributions by their dynamic
  RBAC permission, and returns only host-safe localized declarative metadata.
  Its response uses the shared `rustok_api::ArtifactUiContributionView` DTO,
  not a server-local descriptor projection. Headless GraphQL exposes the same
  projection through `artifactUiContributions(installationId)`; both
  transports share one server adapter, receive locale only from resolved
  request context, and omit unavailable exact-locale contributions. GraphQL
  `executeArtifactUiAction(installationId, contributionId, input,
idempotencyKey)` is the corresponding headless action path. It resolves the
  contribution to its admitted Command binding before using the same effective
  policy, dynamic-RBAC, durable-idempotency, sandbox-dispatch, and audit path
  as REST; it cannot select a raw binding ID.
  Callers cannot select a locale; an unavailable exact locale omits the
  contribution without fallback. Its audit companion
  `GET /api/artifacts/{installation_id}/ui/contributions/{contribution_id}/audit`
  resolves and authorizes that same contribution before returning its redacted
  binding-specific evidence. Headless GraphQL exposes the same evidence through
  `artifactUiActionAudit(installationId, contributionId)` using that exact
  contribution-resolution and dynamic-RBAC path. Both audit transports project
  the one `rustok_api::ArtifactBindingExecutionAuditEntry` DTO and do not expose
  a raw binding selector. All five routes resolve only an active exact
  installation and check the binding's dynamic RBAC grant. The three execution
  routes enforce JSON and shared durable binding-idempotency limits through
  `rustok-modules` and call the shared sandbox executor rather than mounting
  artifact routers or injecting dynamic GraphQL fields; the audit route does
  not dispatch the artifact.
- `development.yaml` keeps `database.max_connections: 30` because heavy admin bootstrap routes like AI control plane resolve several GraphQL root fields in parallel. This is a local debug guardrail for both admin panels, not a new production contract.
- Routed artifact HTTP and UI-command bindings accept an optional non-nil UUID `Idempotency-Key` only when their admitted binding declares an idempotency policy. The server creates the tenant-matched `ModuleCommandContext`; the owner receipt binds actor, trace, correlation, request digest, and UUID key before it can replay a stored binding response.
- For registry/governance surfaces the server remains the canonical validator of lifecycle policy, `reason` / `reason_code` contract and allowed action set; thin clients may do preflight but do not define policy locally.
- Registry release, publication, and validation adapters obtain their shared transactional governance aggregate through `ModuleControlPlane`; host authorization and artifact storage remain adapter concerns. A live validation enqueue requires a non-nil UUID `Idempotency-Key`, the caller-reviewed `expectedRequestRevision`, and explicit `retryRejected` (default false). The owner checks current management/owner authority under the request lock before receipt replay, and binds the reviewed revision, actor, principal and retry intent; trace and correlation are audit evidence. A rejected request is retryable only with durable worker-validation failure evidence and no manual rejection event; free-text reasons and same-timestamp event ordering cannot grant retry authority. A remote validation claim returns the owner-issued `requestRevision`; a terminal runner request must return it as `expectedRequestRevision`, so claim and terminal stage transitions use the same request CAS. Heartbeats only renew an already-issued operational lease.
- First startup checks the bootstrap manifest against the compiled module
  registry before persisting the active composition in `platform_state`. A
  rejected manifest leaves the active row absent so a corrected deployment can
  retry first startup. Subsequent starts read the active snapshot from the
  database. An explicitly configured manifest must be readable and valid;
  the embedded default is only used when the implicit on-disk default is absent.
- Composition install/uninstall/upgrade share owner admission and full manifest
  validation. Native install, uninstall and exact local package version upgrade
  only enqueue an immutable `platform_candidate:<revision>` build against the
  current serving base. Unsupported membership changes are denied rather than
  falling back to immediate replacement. A candidate build never switches
  serving composition, even when compilation succeeds. Candidate preflight
  rejects drift in any explicit target package version pin, including retained
  modules. The generic trusted
  manifest/build adapter rejects any module-entry difference (including
  version or source); non-module composition writes can still atomically
  CAS-update `platform_state` and enqueue a `platform_state:<revision>` build.
  Verified whole-distribution release admission and observed rollout cutover
  remain separate requirements. Both
  paths commit build enqueue and the owner receipt together. The authenticated
  transport supplies a positive expected revision and UUID idempotency key;
  exact retries replay the original build. The build request identity is
  distinct from the composition snapshot identity.
  New build receipts preserve the persisted execution plan and reason. Exact replay of receipts written before this fix preserves the original, possibly incomplete response; query the build read surface for current state.
- Server module-control-plane adapters construct `ModuleControlPlane` once per scoped operation and obtain composition, lifecycle, installation, or sandbox-policy services only through that owner facade. Static tenant enablement, normalized settings, post-hook retry, and compensation share the owner-owned `module_static_tenant_lifecycle` aggregate: its inherited/default revision is zero, each authenticated command carries a tenant-matched `ModuleCommandContext` plus its aggregate revision, and its execution claim fails concurrent work closed. The lifecycle journal and settings receipt retain actor, trace, correlation, and idempotency evidence. Lifecycle replay matches tenant, idempotency key, module, requested state, expected revision, and recovery source when present; settings receipts also bind the actor. Trace and correlation remain observability evidence. The settings writer completes its exact owner-operation receipt in the same transaction as settings persistence, revision advancement, and claim release; direct model writes, server-built lifecycle state, and native settings write fallbacks are not production contracts. GraphQL derives tenant, actor, trace, and `modules:manage`, requires a non-nil UUID plus non-negative expected revision, and returns the owner-issued next revision. `module_operations` retains hook lifecycle status as `validated/running/committed_hook_pending/committed/committed_hook_failed/failed/orphaned`; only pre-validation failures create no journal row. GraphQL maps canonical lifecycle/recovery facts to transport errors (`BAD_USER_INPUT`, `IDEMPOTENCY_CONFLICT`, `REVISION_CONFLICT`, `MODULE_HOOK_FAILED`, `INTERNAL_ERROR`), with idempotency conflict non-retryable; admin/SSR clients must not remap these fields.
- GraphQL `moduleRegistry`, `installedModules` and `tenantModules` return
  bounded owner pages with `rows`, `totalCount`, and `snapshot`. A continuation
  uses the offset and snapshot of the first page; if the visible projection
  changes, the client must start over. The same contract serves native Admin.
  `tenantModules` reads explicit override/settings snapshots through the owner
  facade. It does not query `tenant_modules` or infer
  effective availability; enabled/denied state remains owned by
  `ModuleEffectivePolicy`.
- GraphQL `artifactTenantLifecycle` and `setArtifactTenantEnabled` expose the
  owner-issued intent state for one admitted Optional artifact. The read
  returns the exact next CAS precondition (one for inherited enabled intent);
  the mutation derives tenant, actor, and `modules:manage` authority from the
  authenticated context and requires a non-nil installation UUID, positive
  expected revision, non-empty reason, and idempotency UUID. It delegates
  directly to the owner lifecycle transaction, so audit/outbox facts and exact
  replay remain owner-owned and raw admission or storage errors never cross
  GraphQL.
- GraphQL `activateTenantArtifact`, `deactivateTenantArtifact`,
  `uninstallTenantArtifact`, and `rollbackTenantArtifact` expose the matching
  owner lifecycle commands only for the authenticated tenant. Their scope is
  constructed from `TenantContext`, never accepted from the client; actor and
  `modules:manage` are derived by the same boundary. Rollback permits no
  target-installation selector: the owner can select only its retained direct
  predecessor after re-evaluating the supplied target capability-grant
  revision and migration rollback mode. There is deliberately no platform
  lifecycle GraphQL endpoint: a tenant-derived permission cannot authorize a
  platform-wide operation, and the transport remains fail-closed until a
  separate platform operator authority is defined. The shared GraphQL module
  authorization extension classifies the lifecycle snapshot as `modules:read`
  and every lifecycle mutation as `modules:manage` before resolver execution;
  resolver-level owner checks remain a second boundary. The same pre-resolver
  guard classifies the immutable composition snapshot as read and the
  operational marketplace registry freshness projection as manage, matching
  their owner-resolver checks. Unlike `moduleEffectivePolicy`, the current
  tenant-scoped `enabledModules` resolver is not classified by that module
  permission guard and does not call `ensure_modules_read_permission`; storefront
  and admin navigation use it. Its list is capped at 100 without a completeness
  marker, so it cannot establish a complete policy at the cap. The intended
  public-versus-admin availability authorization and a complete projection need
  an explicit contract before widening or replacing this surface.
- GraphQL build history and active-build reads use the host-composed read-only
  `rustok-build::SharedBuildControl`. Pagination limits are enforced by the
  owner, and the transport does not import build persistence entities. These
  reads and the GraphQL buildProgress subscription require HostAuthority::Read;
  the module GraphQL permission extension does not treat them as tenant module
  reads.
- Native admin and GraphQL marketplace reads share the host-composed
  `SharedModuleMarketplaceCatalog`. The server adapter combines active local
  composition with configured remote registry providers, applies durable
  governance projection once, and attaches the owner-derived registry
  lifecycle snapshot for detail reads. Transport adapters perform DTO mapping
  only and do not scan the workspace or recreate governance policy. A
  production remote registry set is configured as a JSON array of unique,
  canonical stable identities and HTTPS endpoints. Endpoints may contain no
  embedded credentials, query, or fragment, and identity is independent from
  endpoint location. List reads may retain the local catalog during a remote
  outage, while per-provider health becomes explicitly degraded in
  `/health/ready`; remote detail transport/contract failures fail closed while
  an explicit remote `404` remains not-found. Slug collisions between
  non-local providers fail instead of selecting one by order, while the local
  manifest remains the explicit authority for its slugs, even when a local
  record is excluded by a filter or the local provider is configured after
  remote providers. The configured remote registry ID does not determine
  provider type or exclude it from freshness reporting. Remote list filters
  still run at the external provider. Paged and legacy unpaged remote responses
  reject duplicate module slugs, noncanonical slug identities and duplicate
  release version identities before caching or recording provider health as
  ready. Both remote list and detail require HTTP 200, and only a detail
  HTTP 404 is an authoritative miss; redirects or partial content are not
  catalog representations. A configured fetch capacity above Tokio's semaphore
  range is a startup configuration error, not a panic.
  Local module search uses the name and description in the caller's release
  projection, including locale fallback, not the pre-projection manifest text.
  The reference HTTP catalog uses the same Unicode case-folding with canonical
  normalization. Search matches substrings in the slug, name, or description;
  categories and tags match whole values.
  Active registry-governed versions receive their immutable installable
  artifact contract only from the module owner projection. The adapter fails
  the catalog read when an active release lacks that contract; it never
  reconstructs registry, descriptor, source-lineage, or trust evidence from a
  checksum or server ORM row.
- Effective module availability now uses the facade's `EffectivePolicyService`, which reads tenant overrides and applies Core/default policy inside `rustok-modules`. The service returns the owner decision with its deterministic revision, typed facts, and denial reasons; server guards, GraphQL, and installer adapters consume only its enabled projection.
- Static module manifests and catalog entries are parsed by the server host, but `rustok-modules` owns module metadata, resolved static-catalog topology (defaults, dependencies, conflicts, and version compatibility), static manifest-versus-registry comparison, settings-schema, marketplace metadata, static UI classification, UI i18n semantics, static HTTP provider exclusivity, crate-local runtime binding normalization, deployment build-surface semantics, and settings normalization before lifecycle persistence with the effective-enablement and Core invariants; server filesystem, registry-fact extraction, and ORM code are adapters only.
- For uncertain lifecycle hook outcomes see `module-lifecycle-retry-compensation-runbook.md`; committed tenant intent is not rolled back automatically. The owner currently rejects new retry and compensation commands because the journal does not establish the original executor identity or external quiescence, even if the aggregate claim is absent. A matching historical committed retry may still be replayed without dispatch. Plans advertise no automatic action; older writers and ordinary new toggles do not yet comprehensively fence legacy uncertainty.
- For server-composed static enable, the host supplies the active manifest schema and the lifecycle owner validates retained settings after acquiring the aggregate claim, before calling hooks. It persists normalized settings with the intent and revision. Unresolved tenant or platform transitions block fresh lifecycle changes; this does not fence static rollouts. Existing semantic lifecycle replays preserve the original operation result.
- Schema lookup rejects unknown modules and missing or unmaterialized package manifests, including inline settings declarations without package evidence. Exact lifecycle replays are checked before a schema lookup failure blocks new enable or enable-direction compensation commands. The filesystem lookup is not release-bound; release images without these files reject fresh settings and enable commands until release-owned schema evidence is wired.
- Registry metadata now follows the common multilingual storage contract: publish/release base rows hold language-agnostic state and `default_locale`, while display metadata (`name`, `description`) live in `registry_*_translations`.
- Registry publication request classification now has one canonical path
  recognizer shared by the outer atomic-claim middleware and the inner
  metadata/authorization policy. Trailing-slash variants of
  `POST /v2/catalog/publish` cannot bypass the ownership/trust-level
  validation and `modules:manage` session requirement just because the
  middleware layers disagree on the URL shape. Rewritten JSON bodies also
  discard their obsolete `Content-Length` and `Transfer-Encoding` headers,
  preserving the verified principal and non-framing headers.
- Registry publish-request translations are written only through the owner create/publication transactions; the server no longer retains a parallel translation upsert helper.
- Registry audit payload no longer holds historical runtime fallback: `registry_governance_events.details` is normalized to a typed shape (`stage_key`, nested `owner_transition`, structured principal objects), and the controller maps lifecycle failures from typed `RegistryGovernanceError`, not from substring matching.
- Registry validation gate projections and final approval require the exact origin-specific durable owner pass event for the current stage ID and attempt. A status-only historical remote/manual pass is blocked. Generic remote claims, renewals and terminal reports cannot act on current owner-evidence gates. The reaper retires obsolete queued/running remote rows and, only when needed, queues a successor in the canonical owner mode under the request revision fence.
- Manual stage reports at `POST /v2/catalog/publish/{request_id}/stages` require reviewed `expectedRequestRevision` and a non-nil UUID `Idempotency-Key` for live calls. The owner checks current review authority under the request lock before receipt replay. All current publication profiles require origin-specific owner evidence; fresh manual reports and dry-run previews for those stages are rejected. The response confirms the original report status, not the newest stage attempt.
- Final registry publication at `POST /v2/catalog/publish/{request_id}/approve` requires a non-nil UUID `Idempotency-Key` and the caller-reviewed `expectedRequestRevision` and `expectedPublisherId` from `approvalPublisherId` for live requests. The owner requires an independently authenticated platform module manager, rejects self-approval by stable principal identity, derives the effective publisher from the locked owner/request, and derives incomplete-stage override evidence under the request lock. Marketplace approval evidence, its audit event, the exact release artifact reference, receipt and one revision increment commit in the same transaction. Replay binds actor, reviewed revision and normalized override reason/code to the existing release; current mutable validation stage state is not reconstructed. Trace and correlation remain audit evidence. A failed publication leaves no new approval fact.
- Live registry yank, unyank and owner-transfer require the caller-reviewed `expectedRevision` from the exact marketplace lifecycle and a non-nil `Idempotency-Key`. Release actions use the existing permanent release authority witness; a status mutation must advance it exactly once under the existing platform/release fence. Owner transfers use a monotonic owner-binding revision protected by database guards. Exact replay binds action, target, reviewed revision, actor and reason code; legacy receipts with no reviewed revision cannot authorize replay. Release authority is rechecked before replay, while the original owner-transfer actor can replay their own committed receipt after relinquishing ownership without another write. Reuse of a release UUID across yank and unyank conflicts. Same-timestamp ABA changes cannot pass CAS.
- Exact registry publish status GET/HEAD requires a live direct user bearer and current request management authority. The handler enforces this even without the routing middleware and returns private, non-cacheable status. Request revision, attachment, owner binding, stage proof, retry policy and actor-visible actions come from one committed owner snapshot. Catalog detail likewise uses a single snapshot for registry versions and lifecycle; subsequent writes still use reviewed revisions and live owner authority. Marketplace GraphQL and native Admin pass a typed direct-user viewer to the shared host catalog; it checks the exact admitted session and credential permission ceiling before owner projection, not merely `modules:read`. Provider lifecycle is discarded, request-only access restricts audit history to that exact request, former publisher access is release-only, and owner/manager actions are actor-filtered. Unrelated and non-direct viewers receive metadata only. Both Admin clients clear private detail on scope change, refresh or failed observation rather than present redaction as absence.
- Live registry review transitions at `POST /v2/catalog/publish/{request_id}/reject`, `request-changes`, `hold`, and `resume` require a non-nil `Idempotency-Key` and a positive `expectedRequestRevision` copied from the reviewed GET status. The host does not substitute the revision from its later authorization read. Under the owner request lock, non-platform reviewers must still hold the persisted owner binding; owner replay precedes the CAS and binds the operation kind, reviewed revision, actor and reason code. Trace, correlation and free-text reason are audit facts. A changed revision or replay identity returns a conflict; a revoked owner is denied. Dry-run previews remain non-mutating and do not reserve an operation key. Request-scoped preview and live controller handlers both require exact live direct-user scope, even without router middleware. Private previews check the same owner action list, review/manage authority and any supplied revision; final approval requires independent manager authority. Staging/signature preview validates origin, current attachment and owner command shape, not external trust/build execution. Publish-create/yank/unyank dry-runs are stateless input-contract checks only, not evidence of live authority or readiness. Owner transfer performs owner authorization/replay preflight before host target lookup; exact replay does not depend on a still-active target, and fresh target errors do not distinguish inactive or cross-tenant/nonexistent users. Creation and enqueue responses confirm original durable command status rather than reading a subsequent lifecycle; callers inspect authorized GET for current status. Live approve/reject/request-changes/hold/resume likewise return their exact immutable owner result with `resultingRequestRevision` equal to the reviewed revision plus one. A successful rejection is an accepted command with status `rejected`, not a failed write. Both native and Next Admin and CLI check exact decision status and revision before settling the operation key. Current warnings/errors/actions are obtained from GET, never a post-command read substituted for a receipt. Migration 000350 preserves history and rejects new duplicate or mutated decision receipts. Migration 000351 fences create/yank/unyank/owner-transfer/enqueue/stage-report receipts against original durable effects. Live validation enqueue returns `resultingRequestRevision` equal to the reviewed revision for an existing-job observation or plus one for new work, including recovery. Historical enqueue receipts omit that field when no revision was recorded. Live stage reporting returns the original stage status and exact reviewed successor; current stage/request state remains a separate GET.
- Live registry release yanking likewise requires a non-nil `Idempotency-Key`. The session and telemetry derive the global-registry command context; the owner locks the exact release and records actor, trace, correlation, principal, privilege, reason, and reason code in an immutable receipt. Only the exact retry succeeds after a yank; changed input fails closed.
- Live registry owner transfer likewise requires a non-nil `Idempotency-Key`. The owner locks the slug binding, records the previous and new owner with actor, trace, correlation, privilege, and reason facts, and accepts only an identical retry.
- Live registry publish-request creation requires a non-nil `Idempotency-Key`. The request ID remains the deterministic business-command identity, while a separate immutable create receipt binds the authenticated actor, trace, correlation, principal, and privilege facts for exact replay.
- Live external-prebuilt and platform-build staging require caller-reviewed `expectedRequestRevision` plus the existing command `idempotencyKey`. A dry-run requires a proven current attachment and returns its `attachmentRevision` and reviewed `requestRevision`; live settlement returns `status: staged` plus the exact `stageRevision`, rather than claiming a possibly stale request lifecycle status. No host authorization read replaces the supplied revision. The owner locks the request before reading its current receipt and verifies that this is the unique latest committed stage of the correct origin and attachment. Older stages are not selected by matching digest or timestamp; same-byte reupload invalidates prior staging. Alloy already supplies its reviewed publish-request revision. Publication evidence/platform admission still need exact generation and stage binding in the subsequent cutover.
- Live registry artifact upload at `PUT /v2/catalog/publish/{request_id}/artifact` requires both a non-nil `Idempotency-Key` and exactly one positive `X-RusTok-Expected-Request-Revision` header copied from the reviewed request, before storing bytes. The owner verifies the physical bytes, separately locks the request and current owner binding at slot authorization and settlement, and records the committed attachment receipt atomically. The response confirms the original submitted attachment revision and byte identity, rather than reporting a later request state. The exact retry is read-only only while that attachment generation is current; a replacement, even with identical bytes, invalidates the old retry. The GET status exposes `attachmentRevision` from the unique latest matching receipt (null when absent or unproven). Validation is a separate operation.
- `GET /v2/catalog/publish/{request_id}` remains a machine-readable operator status contract: without bearer auth it returns a status-driven superset `governanceActions`, and with a session-backed user bearer it scopes request-level actions to those actually allowed for that principal.
- The registry-governance service carries the owner-issued
  `ModuleGovernancePublishRequestStatusSnapshot`, nested
  `ModuleGovernanceRequestSnapshot`, and host-only
  `ModuleGovernancePublishArtifactDownloadSnapshot` directly. It has no
  server shadow DTOs or owner-to-server field-copy adapters; the controller is
  the sole mapping point to browser-safe `rustok_api` response contracts.
- External-prebuilt staging requires `artifactDigest` (the metadata attachment SHA-256), `artifactRegistry`, `artifactRepository`, `artifactManifestDigest`, `payloadDigest` (the executable), and `descriptorDigest` (the finalized descriptor). These must match the `external_artifact` identity in the author metadata bundle built by the owner contract. The authenticated operator records reproducible source and exact independently verified provenance plus quarantine review; no caller-supplied actor identity is accepted. Stage before triggering validation. The worker uses its configured external repository, independent mTLS pull and trust verifier; only the claimed job may record exact platform admission. Legacy metadata-only stages remain audit history and cannot satisfy new validation; legacy approved requests need the reviewer to request changes and the author to upload corrected metadata before revalidation. An automatically rejected request may be restaged by an authorized operator before explicit retry; manual rejection remains terminal.
- Registry artifacts are never read or written through server-local filesystem paths: persisted state stores only `artifact_storage_key`, owner services call the shared `ObjectStore` directly, and `GET /v2/catalog/publish/{request_id}/artifact/download` returns a bounded, checksum-verified private attachment only to a live direct user with current owner authority. The host repeats its credential and exact attachment checks after storage IO; no generic runner token or transferable signed URL authorizes access to unpublished source material. Validation is selected by immutable artifact origin: platform-built and external-prebuilt uploads retain the bounded metadata-bundle contract, while `alloy_authored` accepts only the bounded canonical Rhai workspace media type. Final Alloy staging still requires that upload checksum to equal the reviewed source-revision digest.
- `POST /v2/catalog/publish/{request_id}/author-signature` accepts an authenticated platform-scoped command context plus immutable signature reference, SHA-256, signer, policy revision, body idempotency key, and live caller-reviewed `expectedRequestRevision`. It never accepts the signed artifact digest: `rustok-modules` locks the publish request, derives its current attached-artifact checksum, persists the signature digest and exact attachment generation in the immutable evidence fact verified at final publication, and records an exact-replay receipt over the context and signature facts (invalidated for current delivery by even a same-byte reattachment) before returning the exact evidence ID, attachment revision, settled request revision and recorded flag. Dry-run returns the reviewed revisions without an evidence ID; clients read status separately.
- Alloy release staging is host-composed on both transports: `POST /api/alloy/scripts/{id}/releases/stage` and the manifest-owned GraphQL `stageRelease` mutation require the authenticated tenant's current script revision, `scripts:manage` plus `modules:manage`, reviewed source digest, publish request ID, and idempotency key. They delegate all marketplace writes to `rustok-modules`; final promotion remains the registry governance approval operation, and publish-status `nextStep` now points Alloy-authored requests to this staging boundary instead of implying direct approval.
- Alloy marketplace import is host-composed on authenticated HTTP `POST /api/alloy/releases/import`, GraphQL `importPublishedRelease`, and remote MCP `alloy_import_published_release` on `/api/mcp/runtime/tools/call` and `/api/mcp/runtime/tools/stream`. The server derives tenant and actor identity, verifies identity-to-binding tenant equality, requires `scripts.manage` plus `modules.manage`, and injects an owner-backed source provider that accepts only the exact active publication projection and verified digest-pinned CAS workspace. The adapter cannot read catalog DTOs, upload objects, or mutable OCI tags. Generic stdio MCP does not advertise this tool because it lacks the server's durable tenant-bound composition. Imported-draft preview and workspace-test execution resolve the immutable parent reference through the owner to the exact active tenant installation and policy on every run; inactive, disabled, stale, mismatched, or missing parent state fails closed without a default policy fallback.
- Marketplace catalog transport exposes only the current `GET /catalog` and
  `GET /catalog/{slug}` contracts. The server router and outbound registry
  clients do not probe or serve version-suffixed compatibility paths.
  Catalog generation fails closed when the active platform composition is
  invalid; it never substitutes a builtin manifest as a legacy fallback. The
  bounded registry client disables redirects and fails startup if its bounded
  client cannot be constructed; it never falls back to an unbounded default
  client.
- The current `module-system` exposes Admin-driven native candidate preparation and progress feedback. Physical distribution admission, observed rollout, recovery and complete production verification remain distinct release-owner work; the managed Recovery boot accepts a separate private serving frame only after exact owner continuity confirmation and monitors renewable Recovery authority without ordinary startup or migrations; rollout of `modules.rustok.dev` also remains an external infrastructure task.
- GraphQL control-plane surface publishes a read/write contract for lifecycle recovery: `moduleOperationRecoveryPlan` and `failedModuleOperationRecoveryPlans` return tenant-scoped retryability/action metadata from `module_operations`, and `retryFailedModuleOperationPostHook` / `compensateFailedModuleOperation` route through `ModuleLifecycleService` and `modules:manage`. New recovery actions currently fail closed; the endpoints must not bypass that restriction.
  Recovery plan projection validates both UUIDs and fails the affected field with a sanitized `INTERNAL_ERROR` rather than panicking or silently omitting a malformed plan. The retry command runs before its response is projected: a projection error does not imply that the command was rolled back. Clients should inspect the operation and use the existing idempotency/revision contract when recovering from an ambiguous response.
- GraphQL auth surface `me.permissions` returns a request-scoped RBAC snapshot for headless/mobile UI gating; this does not replace server-side permission enforcement on mutations/queries.
- `PUT` and `DELETE /api/rbac/artifact-permissions/roles/{role_id}` are the
  host transport for RBAC-owned explicit artifact permission grants. They
  require `modules:manage`, derive tenant and actor identities from trusted
  request context, and accept only an exact admitted installation, registered
  permission key, and idempotency key. The routes never write static
  `role_permissions` and do not auto-grant anything at installation time.
- MCP remote bootstrap surface `POST /api/mcp/runtime/bootstrap` performs a token-to-runtime-binding handshake through MCP owner persistence for non-stdio transport: accepts Bearer/plaintext MCP token, returns tenant/client/token binding and effective access context, updates last-used timestamps and writes an audit event `remote_session_bootstrapped` with correlation id. Remote tool transport is complemented by `POST /api/mcp/runtime/tools/call` for JSON invocations and `POST /api/mcp/runtime/tools/stream` for SSE invocations of core registry tools (`mcp_health`, `mcp_whoami`, `list_modules`, `query_modules`, `module_exists`, `module_details`), Alloy scaffold draft tools (`alloy_scaffold_module`, `alloy_review_module_scaffold`, `alloy_apply_module_scaffold`), remote-only Alloy script authoring tools, published-release import, and source-free deleted-evidence retention tools. Script authoring, published-release import, and retention authority resolve the durable binding, require their declared permissions, verify identity-to-binding tenant equality, derive actor provenance, and construct the same `SharedAlloyRuntime::scoped` owner service used by HTTP/GraphQL where applicable. Source-bearing authoring and published-release import metadata is redacted before audit persistence; retention remains source-free. Generic stdio/in-process MCP cannot advertise those owner-bound names. Scaffold tools use the MCP-owned persisted draft store, so stage/review/apply go through `mcp_scaffold_drafts` and its audit surface. Remote MCP stage/review/apply operations are bound to both the authenticated tenant and the exact MCP client that staged the draft; tenant-level admin management remains separately available through the guarded management API. Scaffold staging also rejects slugs that cannot produce a valid Rust module type. Because apply writes to a process-wide host workspace, it additionally requires `HostAuthority::Manage` via `X-RusTok-Host-Token` backed by `RUSTOK_HOST_AUTHORITY_CREDENTIALS`; tenant-scoped `mcp:manage` alone cannot authorize a host filesystem write. Management audit events preserve the authenticated principal ID and type for both human and service-client callers; human-user foreign keys are populated only for human actors. Successful apply audit metadata records the host operator actor separately from the tenant/client actor. Before claiming a draft, apply takes the permanent `.rustok/scaffold/lock` OS lock shared with native `cargo xtask scaffold`, and refuses to proceed while native recovery markers are present. The complete crate is written under a unique private staging directory inside `.rustok/scaffold` and published to `crates/modules/<crate_name>` with one same-filesystem no-replace directory rename; stale private staging directories are cleaned only under the lock. Filesystem publish/cleanup failures and ambiguous post-publish database-finalization failures move the draft to `recovery_required`, blocking retries until an operator reconciles the target workspace. If a request or server process is interrupted before a terminal state is persisted, the draft may remain `applying`; that state is also quarantined and must be reconciled before an operator resets it for retry. Remote correlation IDs are normalized:
blank values receive a generated UUID, while supplied values must be 1–128 printable ASCII
characters before they are persisted or used as SSE event IDs.
  The three exact remote runtime POST routes delegate MCP credential validation
  to the MCP owner rather than the ordinary user-JWT middleware; host authority
  and the existing tenant routing gate remain in force. A request supplies one
  credential transport (Bearer or body plaintext token); duplicate Authorization
  fields and mixed transports are rejected before runtime binding. Middleware
  preflight for dynamic management IDs follows the router's path shape, leaving
  percent decoding and UUID validation to Axum's typed extractor. Source
  regressions are authored but not executed.
- The hybrid product installer is introduced through `rustok-installer` and
  `rustok-installer-persistence`. The latter owns the shared SeaORM database,
  durable-state, and bootstrap-writer adapter. `/api/install/*` delegates plan,
  receipt, preflight and execution semantics to these shared crates; the web wizard
  must not become a separate bootstrap implementation. The server binary has
  no `install` parser. `rustok-installer-cli` owns `install plan`, `install
preflight`, `install apply`, `install status`, and `seed apply`; apply uses
  the shared executor-port extraction rather than server code.
- The HTTP adapter binds one portable instance root before preflight. Production
  requires host-selected `RUSTOK_INSTANCE_ROOT`; local storage and filesystem
  release materialization derive `storage` and `releases/platform/sha256`
  beneath it through `rustok-runtime::InstanceLayout`.
- For distributed plans the HTTP adapter discards any client-supplied bundle
  identity. It accepts the locally configured
  `RUSTOK_INSTALL_DISTRIBUTION_RELEASE_ID`, resolves the exact preparation,
  bundle-root, and role-set identity from the current admitted
  `rustok-modules` ledger. A fresh target instead configures
  `RUSTOK_INSTALL_BASE_DISTRIBUTION_RECEIPT` and
  `RUSTOK_INSTALL_BASE_DISTRIBUTION_PUBLIC_KEY`; the host strictly verifies the
  bounded signed receipt and executable composition before mutation. The two
  authority sources are mutually exclusive, and all client-supplied bundle or
  receipt values are discarded. The old
  per-role `rustok-build` activation adapter has been removed. Distributed
  apply remains unavailable until the single owner-controlled rollout adapter
  and verified fresh-bootstrap owner-ledger import are composed.
- The HTTP adapter for the Leptos wizard is available as a thin surface on top of the same
  pipeline: `GET /api/install/status`, `POST /api/install/plan`,
  `POST /api/install/preflight`, `POST /api/install/apply`,
  `GET /api/install/jobs/{job_id}`, and
  `GET /api/install/sessions/{session_id}/receipts`. HTTP `apply` starts a
  background job and returns `202 Accepted` with `job_id`; the wizard must poll
  the job status and read persisted receipts for progress UI. The host reserves
  the local installer slot only after validating the request and checking the
  persisted running-job fence. A single runtime-supervised task then owns both the durable
  `running` row creation and its executor work; the runtime retains its `JoinSet`
  handle and closes admission during shutdown. The HTTP response awaits the
  creation acknowledgement, but disconnecting cannot interrupt the claim-to-run
  handoff or leak the local slot. Shutdown waits up to 60 seconds for accepted
  installer work, then aborts and joins it while leaving any still-running
  durable claim in place for operator reconciliation. Failed claims release the slot and preserve the
  409 conflict/500 storage-error mapping. New apply requests receive 503 while
  host shutdown is active. Neither this mechanism nor the existing unique
  running-job index recovers a job after process termination: ambiguous effects
  must be reconciled against durable receipts before an operator releases the
  global installer fence. A failed pre-execution HTTP claim now attempts an
  exact-identity, bounded CAS against a possibly committed-but-unacknowledged
  `running` INSERT before releasing its process-local slot; a missing row is
  harmless and a different job/session/submission or terminal status is never
  overwritten. This is best-effort when storage is unavailable and never
  relabels a job after the installer executor has been entered. The runtime
  task registry also checks the terminal stop signal under its admission
  mutex, before spawning or creating a durable claim, even when the installer
  drain has not yet started. A rejected request releases its local reservation
  and receives the existing 503 response. Previously admitted jobs remain
  owned by the drain. Focused regression sources are unrun.
  If shutdown is detected after durable claim
  creation but before executor entry, the background owner transitions that
  unstarted job to `failed` and releases the slot, instead of beginning new
  installer side effects. A stop racing after the executor's final admission
  check still requires operator reconciliation of any interrupted effects. Mutating HTTP install
  requests support a setup-token guard via
  `RUSTOK_INSTALL_SETUP_TOKEN` and header `x-rustok-setup-token` or
  `Authorization: Bearer <token>`; production-security-mode HTTP apply
  without a setup token is rejected, including in release builds whose
  `RUSTOK_ENV` label is `staging`. These are mutually exclusive ways to present the setup
  credential: requests containing both headers are rejected rather than
  selecting one source and ignoring the other. `/api/install/*` intentionally bypasses the tenant resolution middleware,
  because the first install runs before a tenant context is created. The CLI remains
  the canonical automation path.
- The tenant middleware resolution contract is fixed by integration tests in
  `apps/server/tests/tenant_resolver_invariants_test.rs`: the active tenant
  is resolved via `header`, `host`, and `subdomain`; a disabled tenant consistently
  returns `403`; a missing tenant returns `404`.
- The provisioning/deprovisioning path must trigger cache invalidation
  (`invalidate_tenant_cache_by_uuid/slug/host`) after create/update/deactivate/
  domain-change operations: the positive cache lives for `TENANT_CACHE_TTL=300s`,
  the negative cache miss lives for `TENANT_NEGATIVE_CACHE_TTL=60s`, so without
  invalidation stale resolver state is acceptable only within these TTLs.
  The regression matrix additionally captures lifecycle scenarios: stale positive
  cache after deactivate/update, negative cache after create-like flow, host
  cache after domain-change, and UUID invalidation.

## Responsibility boundaries

`apps/server` is responsible for:

- transport adapters, middleware, request/runtime context, and host wiring;

- the overall GraphQL schema surface and Leptos server-function entrypoints;
- composition of owner-owned AI GraphQL roots from `rustok-ai` and the narrow RBAC persistence adapter
  `AiGraphqlRoleSlugProvider`; AI resolver/DTO surface is not placed in `apps/server`;
- composition of `rustok-media::MediaQuery`, including owner-owned `mediaUsage`; media resolver/DTO
  are not placed in server `SystemQuery`;
- composition of dashboard order statistics via `rustok-order::load_order_stats_snapshot` when
  `mod-order` is enabled; SQL and DTO for order analytics belong to `rustok-order`, not
  `apps/server::RootQuery`;
- composition of dashboard post statistics via `rustok-blog::load_blog_post_stats_snapshot` when
  `mod-blog` is built; Blog owns the tenant-scoped counts and the reduced build returns zero.
  The database baseline CLI does not profile the retired Content query as this dashboard path;
- host-level user dashboard statistics and recent user activity via
  `services::dashboard_user_activity`; `RootQuery` only maps service DTO into GraphQL DTO and does not
  contain SQL/read-model logic for these dashboard widgets. The host reader
  compares decoded SQLite timestamps by instant for period counts and recent
  activity, rather than relying on timestamp text ordering. Recent activity
  retains only the requested number of rows; PostgreSQL still aggregates and
  orders in SQL;
- manifest-driven composition of owner-owned `flex::graphql::FlexQuery` / `flex::graphql::FlexMutation` and
  registration of the concrete persistence adapter in `FlexGraphqlRuntime`; standalone Flex
  and attached field-definition resolver/DTO/error/RBAC/event mapping is not placed in `apps/server`;
- Axum REST handler for standalone Flex, which uses owner-owned `flex::rest`
  request/response DTO, request-to-command mapping, and view mapping; the server does not own Flex REST contract types;
- SeaORM adapter for standalone Flex, which stores persisted schema rows,
  but performs fields_config parsing/schema build/serialization, localized key derivation, row-to-view mapping, normalize/defaults/strip/validate, shared/localized split, read resolution, and PATCH merge via owner-owned helpers from `flex::standalone`;
- field-definition registry bootstrap, which registers donor persistence adapters for `user`/`order`/`product`/`topic`,
  but delegates row-to-core `FieldDefinition` mapping, `FieldDefinitionView` shape mapping, command-to-adapter-input conversions, persisted JSON shape helpers, and lifecycle policy/event construction to owner-owned `flex::registry`;
- event publisher selection before host providers capture their dependencies.
  Flex REST and GraphQL and static module-settings mutations use that writer
  within their owner transactions;
- bootstrap of the common module-owned event runtime via `ModuleRegistry` and `EventDispatcher`;
- health/runtime guardrails, build/release orchestration, and operator control-plane endpoints;
- installer HTTP/CLI adapters on top of `rustok-installer`, install locks, and
  persisted installer session receipts;
- composition of RBAC-owner decisions with auth/session context and host-level
  observability. Permission resolution and persisted role/grant readers belong
  to `rustok-rbac`.

`apps/server` must not:

- duplicate module-owned domain services, storage, and permission logic;
- replace module interaction contracts with its own ad hoc conventions;
- turn a cron, relay worker, or maintenance task into a pseudo-`event_listener` bypassing the module runtime contract;
- break the dual-path contract between GraphQL and `#[server]` when adding a new internal path.

## Shared richtext frame assets

When the server hosts the Leptos admin static fallback, it exposes the
content-owned `/richtext/frame` router at the site root. An admin-only host
mounts this router directly; when a storefront is also embedded, the storefront
composition supplies it once. This is required because the admin shell loads
`/richtext/frame/leptos-adapter.mjs` as a root-relative URL.

The frame document uses `Cache-Control: no-store`; the stable Leptos adapter
and asset manifest are revalidated, while only content-addressed frame JS/CSS
assets receive a one-year immutable cache. The admin fallback applies the same
rule to its own assets: stable names such as `output.css` are revalidated and
fingerprinted files may be cached immutably. Static asset validators use weak
ETags from the bundle metadata’s complete SHA-256 digest of the decoded asset,
without rehashing on each request. The outer HTTP edge can apply different
content encodings without changing the validator. GET and HEAD revalidation
uses weak comparison across all If-None-Match field lines; both 200 and 304
asset responses declare Vary: Accept-Encoding. Source regressions are authored,
not run. The security middleware recognizes
the frame path and uses the frame CSP, `X-Frame-Options: SAMEORIGIN`,
`no-referrer`, and disabled browser capabilities. It does not create a second
editor bundle or pass auth, tenant, locale, or document data to the frame URL.

## Concurrent PostgreSQL fixture ownership (2026-12-24)

The ignored Blog Comments schedule audit and RBAC concurrency server
targets use the shared owned PostgreSQL fixture. They require explicit
disposable RUSTOK_MIGRATION_SMOKE_ADMIN_URL, service migrations run on the
owned primary, and the independent second pool is registered before
the owner test starts. The schedule CAS races still use two real blocking
workers with a barrier, now joined in a synchronous thread scope before
the fixture can clean up. RBAC races poll all independent transaction
futures together (including eight generation reservations), preserving the
barriers, lock waits and timeouts without detached tasks. The ordered role
lock test polls the writer and observation together and retains early
completion as a failure, then rolls back the holder before awaiting the
writer completion.

Source migration only: PostgreSQL runtime evidence is pending. The
existing RBAC runtime evidence workflow includes the RBAC concurrency
target; Blog schedule audit can be selected separately with the explicit
database configuration. The subprocess fault, durable recovery and Redis
restart harnesses are separate remaining migrations; their external
process/proxy cleanup requires additional ownership treatment.

## Health and runtime guardrails

- [health.md](./health.md) is the canonical document for readiness, runtime guardrails, `registry_only` smoke, and rollout evidence.
- `apps/server` must explicitly distinguish between `DeploymentProfile` and `settings.rustok.runtime.host_mode`.
- For reduced hosts, the health/runtime surface must describe the actually deployed runtime, not the full monolith by default.

## Platform Translation PostgreSQL fixture ownership (2026-12-24)

Eight server contracts in the Alloy, Flex, OAuth, SEO and Taxonomy families
use the [shared exclusive PostgreSQL fixture](../../../crates/utils/rustok-test-utils/docs/implementation-plan.md#database-isolation).
The tests require an explicit disposable `RUSTOK_MIGRATION_SMOKE_ADMIN_URL`,
reuse the owned primary, and register every independent replica, observer,
recovery and deletion pool. Flex and Taxonomy phase-boundary pool closures
remain explicit: observations must occur after the preceding replicas have
closed. The supervisor still tracks these pools (closing a closed SQLx pool
is safe) and handles early failures and terminal cleanup. Former post-close
teardown sleeps are removed; controlled race deadlines and polling are
unchanged. The separate Flex selected-journal logical WAL/replication-slot
scenario originally already created exclusively but could leak resources
on panic or cancellation. The follow-up now uses the same supervisor. On
PostgreSQL 16, database deletion removes its inactive database-specific logical
slots under the database lock, but refuses an active slot
([PostgreSQL 16.16 drop implementation](https://github.com/postgres/postgres/blob/REL_16_16/src/backend/commands/dbcommands.c)).
No global slot-name drop is needed. The selected-journal test checks the slot
is absent after cleanup; a new disposable logical WAL case proves a duplicate
slot in a different database fails with SQLSTATE 42710, that cancellation
removes the owned inactive slot and database, and that an independent sentinel
slot survives both paths. No live publisher or broker is started; production
journal, checkpoint admission, and Flex assertions remain unchanged.

Owner evidence is pending. Use the existing scoped workflows, or the
following targets with `cargo test --locked -p rustok-server --no-default-features`, their stated `--features`, and `-- --ignored`:

| Feature profile | Integration target |
| --- | --- |
| mod-alloy | alloy_script_presentation_translation_target_postgres |
| mod-flex | flex_schema_translation_target_postgres |
| mod-flex | flex_standalone_translation_policy_rbac_postgres |
| mod-flex | flex_standalone_translation_target_postgres (all three ignored tests require explicit disposable PostgreSQL with logical WAL; existing owner workflow enables it) |
| mod-translation | oauth_app_translation_target_postgres |
| mod-seo,mod-translation | seo_translation_target_postgres |
| mod-taxonomy,mod-flex | taxonomy_category_flex_translation_policy_rbac_postgres |
| mod-taxonomy,mod-flex | taxonomy_category_flex_translation_target_postgres |

Record actual executed counts and the tested revision per owner; do not
treat skipped or unexecuted tests as evidence.

## Verification

Minimum local verification path for changes in `apps/server`:

- targeted `cargo check` and `cargo test` on affected crates and transport slices;
- for build/profile wiring changes, separately verify at least one reduced build without embedded UI and one module-sliced profile such as `mod-commerce`-only or no-commerce content host, so that the server binary does not pull in extraneous surface dependencies;
- `cargo xtask module validate <slug>` for modules whose host wiring or manifest contract has changed;
- targeted contract checks for GraphQL, REST, server functions, and health/runtime surface;
- separate check of health/runtime paths if deployment profile, `host_mode`, or remote executor/runtime guardrails are affected.
- export API contracts via `node scripts/verify/export-reference-artifacts.mjs artifacts/reference`; the Bash wrapper `scripts/verify/export-reference-artifacts.sh` is intended for CI and Unix environments.

### Commerce-family Translation PostgreSQL fixture ownership (2026-12-24)

The six server composition tests for Commerce Collection, Fulfillment Shipping
Option, Inventory Stock Location, Marketplace Seller, Pricing Price List and
Region use the [shared owned PostgreSQL fixture](../../../crates/utils/rustok-test-utils/docs/implementation-plan.md#database-isolation).
The supervisor exclusively creates the database, registers the primary and
two independently opened replica pools, and performs cleanup after the work.
Four former post-close teardown sleeps are removed; cleanup awaits the pools
and the database drop instead. Each ignored test requires an explicit disposable
`RUSTOK_MIGRATION_SMOKE_ADMIN_URL`; there is no implicit localhost fallback.
The registered owner provider, migrations, tenant and revision isolation,
race, replay and cursor assertions are unchanged.

Scoped owner evidence is pending. Use the existing feature-sliced
PostgreSQL Evidence workflows or the following exact targets (each with
`--locked -p rustok-server --no-default-features` and `-- --ignored`):

| Cargo feature | Integration target |
| --- | --- |
| `mod-commerce` | `commerce_collection_translation_target_postgres` |
| `mod-fulfillment` | `fulfillment_shipping_option_translation_target_postgres` |
| `mod-inventory` | `inventory_stock_location_translation_target_postgres` |
| `mod-marketplace_seller` | `marketplace_seller_translation_target_postgres` |
| `mod-pricing` | `pricing_price_list_translation_target_postgres` |
| `mod-region` | `region_translation_target_postgres` |

Record the checked-out revision and executed test count for every owner.
A build or a zero-test run is not runtime evidence.

## Related documents

Artifact MCP calls consume the owner-issued `ArtifactCapabilityScope`; server
identity checks use its exact installation/release matcher and audit stable
owner/installation facts. MCP no longer carries a data-contract revision or
data namespace. It remains subject to host alias/tool policy and durable audit.
Logical-secret scope/storage now uses independently persisted opaque secret
instances and exact installation authority. Updated secret runtime fixtures,
host management/use fences, and stateless MCP runtime verification are tracked
in the module control-plane owner plan. The RBAC request-boundary fixture uses
actual platform/RBAC migrations without unrelated PostgreSQL-only product
migrations; its failed broad SQLite setup is not authorization evidence.

Artifact data maintenance holds belong to `rustok-modules`. Structured pages
reserve immutable request/frozen evidence before writes and retain source/target
between pages through the same database guards used by object migration, purge,
and recovery CAS. GraphQL maps `NamespaceHeld` to a sanitized precondition error;
it does not expose storage details or implement a second hold policy. The purge
host adapter binds operation context and delegates transaction-current permission
resolution to `rustok-rbac`; that read alone is not a revocation or write fence.

- [Health and runtime guardrails](./health.md)
- [Backend module guides](../../../docs/backend/README.md)
- [Library stack](./library-stack.md)
- [Axum runtime and operations CLI boundary](../../../DECISIONS/2026-07-02-axum-runtime-and-ops-cli-boundary.md)
- [Event transport contract](./event-transport.md)
- [Event flow contract](../../../docs/architecture/event-flow-contract.md)
- [Manifest layer contracts](../../../docs/modules/manifest.md)
- [Runbook retry/compensation lifecycle hook failures](./module-lifecycle-retry-compensation-runbook.md)
- [Documentation map](../../../docs/index.md)

## Product Media release delivery

The background-worker role starts Product Media delivery with `mod-product`, independently
of the embedded `mod-media` adapter. Lifecycle reservation is atomic before spawn. Each
batch reads one selected `ProductCatalogCommandRuntime` and drains through that owner's
embedded CatalogService; it never pairs the host-default database with a separately shared
Media reference port. Absent capability or an external Product profile does not authorize
local fallback. Pending owner replacement requires an explicit drain/cutover, not hot
repointing. See the [Product retention runbook](../../../crates/modules/rustok-product/docs/media-reference-retention.md)
for caller identity, bounded IO, operator permissions and unexecuted runtime gates.

## Bounded server review: route policies, reporting, static assets, metrics (2026-10-29)

- Path-scoped rate limit policies match only the configured route and its
  slash-delimited descendants. Similar-looking unrelated paths never consume
  an authentication or readiness-specific quota.
- The root GraphQL `dashboardStats` query requires an authenticated caller
  with current `analytics:read` authority. `recentActivity`, which contains
  user email addresses, requires current `users:list` authority. Both are
  guarded by the shared sensitive-field GraphQL document preflight policy and
  in the resolvers. A document containing both fields requires both effective
  permissions; a single-field document does not acquire the other field's
  permission requirement. The mounted native dashboard server functions also
  enforce these field-specific permissions against the authenticated tenant
  before querying data. Native query failures are redacted, and both recent
  activity transports order by creation time and then immutable user ID,
  descending, to keep limited result sets deterministic.
- The root GraphQL user connection orders results by creation time then
  immutable user ID, and treats search text literally rather than allowing
  SQL LIKE wildcards to expand the result set.
- A healthy outbox with zero pending events reports a pending lag of zero and
  a successful metric collection status; database failures still yield unknown
  metrics instead of false success.
- Flex field-definition broadcast invalidation clears cached schemas and advances
  fill generations when the consumer exits or panics, then clears again after
  a replacement subscription is established. Replacing a terminated runtime
  consumer follows the same subscribe-before-clear ordering on the shared cache.
  This fences stale fills from the subscription gap; the durable generation
  reconciler and cache TTL remain the recovery mechanisms while the listener
  is unavailable. Source regressions are authored but unrun.
- Tenant-scoped DLQ listing reports the total matching failed events independently
  of its bounded response page, and resolves equal timestamps with stable ID ordering.
  The indexed UUID tenant predicate and the legacy JSON text predicate use
  independently typed bind parameters on PostgreSQL and SQLite. Both list and
  atomic replay keep the canonical tenant precedence; null or malformed
  canonical JSON does not grant access through the nested legacy key.
  A transaction-local PostgreSQL regression fixture is authored but unrun.
- Refresh-token rotation verifies that the referenced user belongs to the
  same tenant as the selected refresh session, preventing a malformed
  cross-tenant reference from issuing a token with inconsistent authority.
- Host shutdown requests a cooperative drain from the module event dispatcher
  before joining it; already admitted dispatches and their handler tasks are
  awaited, and the host five-second deadline aborts the dispatcher task only as
  an emergency fallback.
- Host shutdown now awaits the payment-provider, paid-order-label,
  marketplace-financial, notification intake/candidate/fanout, Forum search
  inbox, and Product media-release worker handles after broadcasting stop.
  Each module drain retains the host's five-second timeout; failures and
  timeouts remain visible to operators. Durable owner-managed work is still
  responsible for retry after an interrupted provider operation.
  Payment provider recovery additionally checks the shutdown signal between
  tenant work items, without cancelling a recovery operation already underway.
  Tenant enumeration uses a bounded, UUID-ordered keyset cursor instead of
  offset pagination, so deletions of earlier tenant rows do not shift pending
  recovery work out of the current sweep.
- Relay polling rejects `relay_interval_ms = 0` instead of starting an
  unthrottled polling loop. Retry backoff requires a nonzero base and a
  maximum at least as large as the base; malformed policies fail at config
  load rather than causing a retry storm.
- Auth retention cleanup logs include OAuth token rows. A sweep that only
  prunes expired OAuth tokens is a reportable cleanup, not an invisible no-op.
- Embedded admin HTML fallback is limited to SPA navigation paths. Missing
  scripts, stylesheets, fonts, images and other recognized static assets return
  404 rather than HTML with status 200.

This section describes only the affected host boundaries, not an exhaustive
whole-crate or workspace audit. Changes require scoped Rust checks and tests
plus any applicable CI gates before integration.

- The Outbox relay supervisor owns passes directly; it restarts panicked
  passes only while admission remains open, and propagates an unrecovered
  panic at shutdown through its own JoinHandle.

## Acknowledged sealed delivery (2026-11-01; source only)

The existing EventRuntime/listener bus remains the single module delivery composition. Fallible
module dispatcher startup binds explicit typed handlers before background relay delivery. The
`outbox` Memory target awaits required sealed handlers and reports failure
to the relay's retry/DLQ policy. With `outbox_iggy`, the broker accepts the
unchanged frame and the independent consumer awaits matching handlers.
Handler failure holds the cursor and source event for recovery. Remote-only
families can advance after validation against the bound registry.
Root `DomainEvent` records delivered by the Outbox relay now await every matching registered
module handler through the same listener registry; an explicit empty registry is valid when no
root handler matches. The generic `EventBus.publish_envelope` broadcast API remains best-effort and
is not the Outbox acknowledgement boundary. Artifact intake and cache/generation wrappers forward
typed frames through the existing chain. No extra bus, raw `sys_events` pipeline or host domain publisher.
See the [accepted root-delivery decision](../../../DECISIONS/2026-11-18-acknowledged-root-event-delivery.md).

The transport-double and regression definitions are **uncompiled/unrun**; they do not certify a
real Iggy connector, persistent receive/cursor ACK, relay/startup/restart/lag/crash windows,
artifact worker or PostgreSQL Search ordering. See the [Core API](../../../crates/libs/rustok-core/CRATE_API.md#acknowledged-sealed-module-delivery-2026-11-01-source-only)
and [Inventory packet](../../../crates/modules/rustok-inventory/contracts/evidence/reservation-events-source.json).

## Current service contexts for selected source work (2026-11-02; source only)

`build_shared_runtime_extensions_with_host_providers` installs the Auth-owned worker context
provider before native source factories. Deployment SecretRef resolution and the canonical current
OAuth resolver/current module availability supply genuine service permissions; no grant set or
actor is reconstructed from events/jobs. The port delegates actor identity to canonical
`AuthContext::port_actor()` (the authenticated service `client_id`, distinct from the separately
verified subject) and resolves credentials through the canonical Secrets cache-bypass operation
on each invocation. The generic
Index materializer owns replay work
registration; existing background-worker role and ModuleWork lifecycle own polling/shutdown.
[Actual configuration/contract](../../../crates/modules/rustok-distribution/docs/inventory-index.md).
Current page failures park terminally; retry/original-job recovery, real credentials/backend/
broker/restart/operator-client evidence remain open. No tests/build/SQL/runtime were executed.

## Related documents

- [Implementation plan](./implementation-plan.md)
- [Crate README](../README.md)
- [Cache Stampede Protection](./CACHE_STAMPEDE_PROTECTION.md)
- [Host authority context and permissions](./host-authority.md)
- [Index reconciliation operator runtime](./index-reconciliation-operator-runtime.md)
- [Index drift diagnosis GraphQL transport](./index-drift-diagnosis-graphql-transport.md)
- [Index drift source page diagnosis](./index-drift-source-page-diagnosis.md)
- [Index drift source page GraphQL transport](./index-drift-source-page-graphql-transport.md)
- [Index replay GraphQL transport](./index-replay-graphql-transport.md)
- [Index replay GraphQL shutdown evidence](./index-replay-graphql-shutdown-evidence.md)


## Server audit continuation — installer HTTP job quarantine (2026-11-24)

HTTP installer jobs now refresh their host-runtime `updated_at` heartbeat
every 30 seconds. An atomic compare-and-set quarantines a `running` job whose
heartbeat is older than five minutes as `recovery_required`. A unique
expression index maps both unresolved states to the same admission key, so a
recovery-required job continues to block a second HTTP apply. The migration
creates the stricter index before dropping the old running-only guard; if
legacy unresolved duplicates exist, migration fails without removing the
previous guard.

The executor now preserves a typed `requires_recovery` classification through
the HTTP adapter. Ambiguous database preparation, owner-schema application,
session creation/claim, receipt persistence, state transitions and post-schema
effects are quarantined instead of being reported as clean failures. The
installer state machine no longer permits skipping `Deploying` or creating
new `failed` transitions, and it does not claim `fresh_install_cleaned` when
no cleanup ran. The global status endpoint projects the durable host job when
the target session is not present in the runtime database; the receipts route
returns a conflict rather than an empty receipt list in that topology.

This is deliberately **not** automatic replay or target-effect reconciliation.
The host job ledger is in the server runtime database while install sessions
and step receipts may live in a separate target database. The HTTP host does
not persist a recoverable target credential/reference, so it cannot safely
open an arbitrary target after process loss. A stale job remains
`recovery_required` until an operator reconciles the target database and
receipts; lease expiry never transfers ownership. Source regressions were
authored, but tests, compilation and formatting were not run at the
maintainer's request.


## Server host follow-up — release CORS, Redis configuration and HTTP diagnostics (2026-11-25)

The composed router now passes the shared release-aware production-security
predicate into the HTTP edge/CORS stack. A release binary with
`RUSTOK_ENV=staging` or `development` therefore remains on the explicit-origin
policy instead of receiving development loopback origins.

Redis rate-limit startup validation now accepts `rustok.cache.redis_url`,
matching the URL precedence already used by `CacheService::from_url`; environment
fallback remains available when the YAML value is absent or blank. The regression
test covers a YAML-only Redis target with both Redis environment variables cleared.

Unmatched-route and embedded-admin rewrite diagnostics now use the fixed
`trace_path_family` vocabulary. Embedded static assets also publish the
representation `Content-Length` on HEAD responses while keeping the body empty.
Focused regressions were added; tests, compilation and formatting were not run
at the maintainer's request.

The explicit `RUSTOK_CORS_ALLOWED_ORIGINS` value is fail-closed even when
the operating system cannot decode it: a non-Unicode value becomes an explicit
empty allow-list and never falls back to development loopback defaults.
Host-only origins with a trailing slash retain the HTTPS default-port rule for
port 443.

## Server follow-up — installer heartbeat ownership and search limiter readiness (2026-11-25)

The installer heartbeat now runs as a sibling future inside the runtime-owned
executor task rather than a detached Tokio task. Completion or forced
cancellation drops the heartbeat even while its database call is pending.
Heartbeat termination or panic does not cancel an admitted installer operation;
the existing status CAS and quarantine policy remain unchanged. A database
operation already submitted before cancellation may still commit, but cannot
revive a non-running row.

Readiness now checks the independent search rate limiter alongside API, Auth
and OAuth when rate limiting is enabled on applicable host profiles. Missing
search limiter state is a critical readiness failure, as with other limiter
namespaces. This does not add a search indexing requirement.

Focused source regressions cover heartbeat cancellation/completion, continued
execution after heartbeat termination, and search limiter readiness. Tests,
compilation and formatting were not run at the maintainer's request.

## Server follow-up — OAuth confirmation scope binding and session cookie failure (2026-11-25)

OAuth browser confirmation now authenticates the effective scope set in
addition to the original optional scope parameter. If a client policy change
expands or narrows omitted/default scopes between GET and POST, the old form
is rejected and the user must confirm again. Reordering or duplication of
equivalent scope entries does not invalidate the set. Code issuance retains
its transactional app/user/consent checks; the MAC version bump intentionally
invalidates outstanding v2 forms. Issuance failure logs use a bounded error code.

First-party login, registration, refresh and logout responses use one
fallible Set-Cookie attachment path. Header encoding failures return an
internal error instead of falsely reporting success; generated credential
headers are marked sensitive. This does not roll back a committed auth
mutation if response construction fails.

Focused regressions are authored for changed/equivalent scope sets, omitted
versus explicit scope, and invalid/valid session cookie headers. Compilation,
formatting and tests were not run at the maintainer's request.

## Server follow-up — rate-limit runtime ownership (2026-11-25)

Per-context rate limiters now reuse the published namespace Arc across repeat
initialization rather than replacing active counters and splitting middleware,
GraphQL and readiness ownership. A synchronous registration gate covers lookup,
publication and maintenance task registration. Shutdown closes and drains the
same registry even if no limiter has been initialized yet; the closed registry
remains installed and rejects late initializers. Only enabled memory limiters
need Moka maintenance tasks. The runtime bootstrap also rejects a stopped host
before setup and before returning success.

Focused source regressions cover preserved counters, Arc identity, one
maintenance task per namespace, and shutdown before/after registration.
Compilation, formatting and tests were not run at the maintainer's request.

## Server follow-up — single-owner event delivery runtime (2026-11-25)

Historical implementation note: this predates standalone Iggy. Read the
[current Events contract](../../../docs/architecture/event-flow-contract.md)
and [operator guide](./event-transport.md) for active ownership and admission.
The historical Outbox-only assumptions below do not apply to new Iggy publication.

EventRuntime initialization now serializes construction per host context and
reuses a published runtime rather than replacing its relay/listener bus or
re-reading the desired profile. Shutdown fences direct initialization before
taking worker snapshots. Pending profile/configuration reads are stoppable;
an Iggy connection already being constructed retains its owner startup path.
The durable publisher transport comes from the same atomic resolver used by
early EventBus and transactional callers. Non-transactional or non-outbox
preinstalled transports fail event runtime startup. Registry-only composition
no longer replaces a concurrently registered transport. The operator settings
service is the canonical active-profile reader used by both GraphQL operations.

An already constructed but unpublished Iggy connector is explicitly shut down
on ordinary listener-start failure or stop before publication; this does not
claim cancellation safety inside the connector's own constructor.

Focused source regressions cover reuse without desired-policy reads, stopped
initialization, and active-profile reporting. Compilation, formatting and tests
were not run at the maintainer's request.

## Access-token tenant admission and registration fixtures (2026-11-26)

The common access-token resolver checks live tenant existence and activation
before resolving direct, delegated or service authority, including global
routes without tenant middleware and requests with an older cached tenant
projection. Database failures remain internal errors. WebSocket lease
revalidation uses the same check rather than a duplicate tenant lookup.
This is an admission-time check, not a global request-cancellation
fence; an already admitted non-credential operation can still finish.
Successful service-token extractor tests now issue signed credentials and
persist matching access rows instead of bypassing the registration contract.
Regression cases authored, unrun by request.

## Session credential tenant deactivation fence (2026-11-28)

Registration, login, refresh, and failed-login lockout writes now acquire the
canonical active tenant row inside their final transaction before any
user/session row lock or insert, and retain it through commit. If tenant deactivation wins, no new session
is issued and failed-login state is not mutated. A refresh request that loses
the fence rolls back and re-reads the user/session under user-then-session
locks; stale replay outside grace is still revoked, but no replacement token is
issued. The replay check deliberately re-reads current session state rather
than trusting a preflight hash snapshot. Logout and explicit revocation remain
security-reducing operations and do not require an active tenant. See the
[tenant admission fence ADR](../../../DECISIONS/2026-11-28-auth-session-tenant-admission.md).
Regression cases authored; full Rust compilation and runtime tests remain
unverified because the workspace check currently fails earlier in
`rustok-outbox-storage`.

## Flex field-definition generation reconciliation

The supervised cache reconciler retains its last applied durable generation
across retry cycles and replacement of a retained finished task. A lower
seed or poll value keeps readiness unhealthy until storage again reports at
least that generation. On every unexpected inner exit, including panic,
readiness is withdrawn and the local cache is invalidated before restart
backoff. Generation zero remains a valid initial seed. The watermark lives
in the server runtime, not across process restarts; intentional database
restoration to an older generation requires an operator-controlled recovery.
Regression cases authored, not executed.

### Expected session lineage precondition

Raw and cookie REST refresh/logout and GraphQL HTTP refresh accept the optional
singleton `x-rustok-expected-session-id` canonical lowercase non-nil UUID.
The server checks the resolved tenant credential against that ID before
rotation or historical replay side effects. A mismatch returns 409 (GraphQL
CONFLICT). Expected cookie logout verifies current/previous/history digest
ownership under a tenant session lock and does not clear a missing or mismatched
credential. The ID is not a bearer credential; absence remains credential-only
startup or explicit raw-token operation. CORS admits the header. Mounted HTTP
and database contention evidence is pending.


## Forum service-boundary path canonicalization (2026-11-26)

Service-principal restrictions for forum authorship, quote relations and
content updates now classify percent-encoded resource IDs using the same
percent-decoding semantics as Axum's Path extractor. Encoded UUID hyphens
can no longer bypass human-only or moderation-only route checks. Focused
source regressions were added; compilation, formatting and tests were not run
at the user's request.


## GraphQL WebSocket terminal operation accounting (2026-11-26)

The WebSocket operation tracker now releases operation IDs for both protocol
terminal messages: successful completion and execution error. This prevents
failed subscriptions from permanently consuming the per-connection operation
budget. Client-cancellation races are covered for both supported WebSocket
protocols. Source regressions were added; tests and formatting were not run
at the user's request.


## GraphQL WebSocket channel context (2026-11-26)

GraphQL WebSocket handshakes resolve their tenant from `connection_init`, after
HTTP tenant/channel middleware has run. Channel resolution is therefore deferred
until the tenant and authenticated principal are known, using the same selector
parsing, trusted-host policy and cross-tenant check as HTTP requests. Deferred
connections now use an uncached durable-generation snapshot rather than the
ordinary HTTP cache. Host, `X-Channel-ID`, `X-Channel-Slug`, and `channel` query
selectors now work for WebSocket connections as well. Source regressions were
added; tests and formatting were not run at the user's request.


## Direct-session mutation and recovery timestamp fences (2026-11-26)

The proving session for password changes and revoke-other-sessions is checked with the database-correlated application clock after row-lock waits and again before commit. The shared session fence includes creation time, sliding expiry, explicit absolute expiry, and the legacy 90-day cap. Session listing uses the same clock and excludes future-created rows. Refresh-token logout remains a security-reducing revocation after a session deadline when the presented digest is still bound to that session; already-revoked or mismatched credentials retain their existing rejection behavior. Email verification records both `email_verified_at` and `updated_at` from the corroborated post-lock timestamp. Regression cases were added; formatting and tests were not run at the user's request.

## Server follow-up — bootstrap side effects and registry runner request boundaries (2026-11-27)

SuperAdmin bootstrap now resolves the normalized existing tenant/account before
validating new credentials. A bad password can no longer create an empty tenant,
and an existing account remains idempotent even when the configured replacement
password is invalid. Regression coverage was added for both cases.

The atomic registry remote-runner middleware now requires one JSON content-type
header before decoding a mutation body. Missing, non-JSON and duplicate content
type values are rejected. Artifact-access fallback routing shares the canonical
remote-runner path recognizer and passes a private verified-authority extension
after stripping the shared secret; the controller fallback no longer needs to
re-read a removed header and rejects duplicate token headers.

Focused source regressions cover password/tenant side effects, runner media type,
path classification, verified-authority propagation and duplicate token headers.
Compilation, formatting and tests were not run at the maintainer's request.

## Debug-safe configuration and connector diagnostics (2026-11-27)

Secret-bearing runtime configuration no longer prints raw values through Rust
Debug formatting. Redis URLs, SMTP credentials, registry runner tokens, search
URLs/API keys, Iggy external credentials, bundled process arguments/environment
values, database URIs, raw host settings JSON, S3 access keys/session tokens, and S3 endpoint/public URLs are
represented only by configured-state metadata. Opaque connector acknowledgement
tokens and Iggy consumer identifiers are also redacted. Focused regression tests
assert that representative secret values do not appear in Debug output.

The changes preserve Debug support for diagnostics while avoiding accidental
credential disclosure in logs or assertion output. Compilation, formatting and
tests remain unrun at the maintainer's request.

## Artifact execution lease clock fence (2026-11-27)

Captured direct artifact request scopes now consult the shared Auth application
clock latch as part of every lease-liveness check, in addition to request-scope
invalidation and the original credential deadline. A clock discontinuity that
is latched while guest work is running therefore fails closed before a later
capability admission or successful output release. The change reuses the
existing process-local clock guard and adds no new clock source or lease.

## Artifact SQL effect fencing (2026-11-27)

For server-composed `platform.data`, `platform.data.objects` and
`platform.events` calls, the host
prepares the Auth clock authority before opening the effect transaction. The
transaction locks the direct tenant/user/session/role authority where
applicable, all artifact activation fences in the exact dependency/co-requisite
closure, active composition and reconciliation state, then re-resolves the
exact active installation and current sandbox grant and compares its
constraints with the execution lease. Security revisions, registry release
authority, selection generations, tenant lifecycle/override intent, deployment
readiness and captured HTTP channel generation are also revalidated under
their owner fences. Those locks remain held through commit; the direct
credential deadline and execution lease are checked again immediately before
commit. Structured-data operations, object metadata/session/chunk transitions
and event-outbox publication use this fence; object put/delete receipts and
upload-completion replay are fenced too. Object namespace migration holds are
checked under the namespace row lock. Physical object-store writes and reads
remain outside the SQL transaction; chunk staging happens before the owner
transaction, object-read output is revalidated after the storage fetch, and
ambiguous writes retain their durable owner receipt for retry.

This is not yet a universal effect transaction. Full effective-policy revision,
operational maintenance authority, deferred/background channel context and
continuous worker/node liveness remain unfenced. HTTP, MCP and secrets do not
share the SQL commit fence and still rely on per-call admission plus
owner-specific checks. The `platform.data.objects` owner fences its SQL
metadata/session/chunk transitions, but physical object-store I/O is not
transactional with SQL and still needs complete ambiguous-outcome recovery and
safe orphan collection. The `platform.http` transport
also disables process/system proxies and bounds DNS plus the full request
deadline, but this does not create an atomic external-effect fence or make
remote timeout outcomes replay-safe. PostgreSQL cross-owner lock
ordering/contention and deployed worker/runtime evidence remain pending. See
the [execution capability lease ADR](../../../DECISIONS/2026-11-27-artifact-execution-capability-lease.md)
and the server [Known Limitations / Pending Implementation](../README.md#known-limitations--pending-implementation).

## Server follow-up — diagnostic secret redaction and SEO worker startup (2026-11-27)

Runtime settings no longer print configured Redis URLs, SMTP credentials, registry
runner tokens, Search URLs/API keys, or Iggy external/bundled environment values
through derived `Debug` output. The affected settings types use explicit
redacted debug implementations, with a regression test that checks the full
`RustokSettings` representation. Existing host/database/JWT and storage
redaction boundaries remain in place.

SEO worker startup now validates `ModuleRuntimeExtensions` before publishing
any worker handles and passes the validated registry snapshot into the task. A
missing extension is returned as a startup error instead of causing a panic in
the spawned worker. Regression tests cover both missing and registered state.

Formatting, compilation and tests remain unrun at the maintainer's request.

## Tenant initial artifact admission (2026-12-25)

The normal application host mounts an operator-only REST preview/confirm
boundary using the Modules owner; worker and registry-only hosts do not mount it.

- `POST /api/modules/artifact-admission/preview` with `slug`, `version`.
  Returns the exact manifest/payload and dependency identities, selected grant
  names and policy revisions, and a `confirmationDigest`.
- `POST /api/modules/artifact-admission` with the same `slug`, `version`,
  `confirmationDigest` and a non-nil `idempotencyKey`. Reuse the exact
  confirmation and key when retrying an uncertain response.

Both requests require the routed active tenant, a direct authenticated
session and current `modules:manage` authority. No client-supplied tenant,
scope, OCI host, graph, grant, descriptor, or verifier policy is accepted.
The deployment selects an exact tenant/release/digest approval and registry
ID/host pair. Only Optional runtime artifacts are eligible; reserved
first-party native slugs (including dependencies) are denied. The server derives a fresh owner review and confirmation digest
over the exact selected graph and explicit sandbox policy before any OCI
request, then uses strict HTTPS anonymous reads of the approved registry,
the isolated mTLS verifier, durable CAS and the real RBAC registrar. At most
two fresh admissions perform external I/O concurrently per host; exact
receipt recovery does not consume a download permit. A successful response returns the installation identity and registration
status; it is not a serving activation or grant to a user role.

The transaction-bound owner authorizer admits the direct credential prefix
before composition/slug fences, checks current RBAC/policy after those
fences and checks the credential deadline at both new-write and receipt
commit. Exact scoped receipt recovery runs before configuration/current
listing/OCI/verifier lookup, and may repair the immutable permission
projection. Application router bootstrap validates opted-in deployment
configuration and requires durable storage. Disabled configuration,
unavailable verifier/storage or authorization denies a new admission. Responses are
private and non-cacheable. See the
[deployment configuration reference](../../../docs/operations/configuration-reference.md#52-initial-artifact-admission)
for the opt-in policy and mTLS settings.

Focused verification (base `495d7b8c`): seven initial-admission tests, ten
additional artifact-security tests and one selected-donor regression passed
under the no-default-feature server profile. The server explicitly enables
the Modules OCI adapter; no workspace-wide tests were run.

The tenant REST operator entry is not a platform-composition
mutation. Both Admin Marketplace tabs consume its shared
`rustok_api::module_marketplace` browser DTOs and explicit reviewed
confirmation. The separate host-only platform preview/confirm paths are
`POST /api/operator/modules/artifact-admission/preview` and
`POST /api/operator/modules/artifact-admission`. They reuse the same DTOs and
exact owner review with Platform scope and no synthetic tenant, but require
authenticated request-scoped `HostAuthority::Manage` from the host credential
header. A tenant session (including SuperAdmin) or host read privilege is
insufficient. Explicit null `tenant_id` in a deployment release policy
approves only platform scope; missing identity is invalid. The host actor,
scope and request authority are rechecked in the owner transaction and
receipt recovery. The authenticated host policy is deployment configuration,
not a mutable user-session or database grant. Platform admission is inactive
and does not grant tenant access. These machine-operator routes are not
browser Admin actions and do not expose host tokens to the clients.
The focused no-default-feature server run passed 13 initial-admission,
seven artifact-security and fourteen host-authority tests (one overlap).
Owner regression passed 53 installation cases and both disposable PostgreSQL
17.12 installation scenarios; the concurrent platform admission creates one
receipt/event and no active selection. Registry/verifier ports in the owner
case are test fixtures. Separate host-only platform lifecycle REST paths now
expose bounded platform inventory, governed automatic start, exact checkpoint,
transition rollback/finalization, deactivation and inactive uninstall.
The machine operator must carry current Host Manage authority throughout the
owner transaction. Fresh serving requires exact global approval including
`allow_platform_serving: true` for the root and frozen platform dependencies;
an admission-only approval cannot select a platform default. The owner
preserves explicit tenant withdrawals across version selection and denies
incomplete cross-tenant RLS visibility. Platform-scoped lifecycle events
invalidate the local and durable shared policy generation for all tenants.
Governed smoke evaluates every applicable composed pool and its retained
predecessor; unrelated runtime pools do not fabricate receipts, and incomplete
or stale topology fails closed. Cross-runtime/ABI replacement requires
maintenance. The transport never exposes tenant authority, arbitrary rollback
targets, or a direct activation path. See the
[deployment reference](../../../docs/operations/configuration-reference.md#52-initial-artifact-admission).
Initial admission selects the registry reader from the cached deployment
policy: strict anonymous HTTPS for public registries, or a separate mTLS
pull-only worker for private registries. The worker owns the read-only
credential exchange and permits exact peer/repository pairs only. The server
receives bounded descriptor/payload frames, verifies the returned identity and
digest again, and reuses the same authorized installer, independent verifier,
CAS and idempotent receipt path. Private failure never triggers anonymous
fallback; exact committed replay still precedes worker access. The separate
disposable HTTPS Distribution 2.8.3 rehearsal verified the actual mTLS
pull-worker process, credential helper, denied peer/repository/lease and
wrong authentication, and multi-frame digest readback with cleaned staging.
The subsequent [signed admission rehearsal](../../../scripts/verify/run-signed-private-admission-fixture.py)
adds the real independent Cosign 3.1.7 verifier, PostgreSQL 17.12, local
durable CAS, RBAC and transactional outbox. It mounts the host admission
service after an already-published catalog projection is seeded and verifies
five signature/trust/provenance/SBOM/repository denials without persisted
admission, stale confirmation, one inactive signed release, and exact replay
through a different database pool with both workers physically unavailable.
Production credential issuer, KMS signing, Marketplace transparency and
fleet-wide rollout remain separate acceptance gates. With the private reader wired, 14
initial-admission checks and 34 distinct related platform lifecycle, artifact
security, and host-authority checks passed under the no-default-feature server
profile (48 total). On the previous platform-lifecycle slice the no-default-feature
server run passed six dedicated platform lifecycle cases and 54 distinct
adjacent admission, security, host-authority and cache regressions. The
mounted application router denies tenant/host-read/missing authority,
scope injection, and non-application host routes. The global cache test
verifies both synchronous local and durable generation invalidation.

The [KMS publication runner](../../../scripts/verify/run-kms-publication-fixture.py)
supports `--server-test-binary` for both WASM publication origins and,
with explicit external hardened-worker configuration, Alloy. The Alloy
entry uses the same mounted router, catalog lifecycle and owner receipts;
see the [runner options](../../../crates/workers/rustok-registry-validation-worker/README.md)
for the separate worker's exact TLS and deployment-identity pins.
It publishes both versions through the actual owner and starts the server
fixture with that same migrated PostgreSQL catalog, before any tenant
installation or synthetic native-composition snapshot. The fixture
initializes the reviewed 14-owner Core manifest and compiled registry; it
mounts the actual tenant resolution and bearer admission middleware, REST
preview/confirm router, merged GraphQL root with production authorization
policies, and the real authentication mutation provider. Fixture-issued
signed JWTs are backed by actual persisted user sessions and canonical RBAC
role assignments. The exact deployment policy, local locale and test
credentials are supplied by the fixture, not a production credential issuer.
It exercises both admitted WASM releases through HTTP preview/confirm,
inactive inventory, governed GraphQL activation/finalization, successor and
retained-predecessor readiness, policy-denied rollback and exact authorized
rollback/replay. A foreign actor cannot recover another actor's command
receipt without configuration; the current direct actor can replay without
registry access. Cross-tenant, insufficient-role and revoked-session
requests fail. Exactly two independent pulls, two admissions, two active
selection events and one rollback are recorded in each tenant scope.
The test uses the production Core thread-stack default (8 MiB), actual local
Wasmtime/CAS and durable Outbox, not a TCP server startup, production IAM,
isolated Rhai pool, fleet or public transparency acceptance.

For the Alloy mode the harness preflights an explicitly supplied real mTLS
worker identity (binary, image and attestation digests plus isolation runtime)
and requires `isolated_worker` with fallback disabled. The authenticated
GraphQL transition checks durable exact per-version smoke-output receipts
against the actual composed pool. A transparent TCP relay cuts only this
fixture's worker connection after the first activation is finalized and the
second release admitted. The expected failure leaves the incumbent serving
and no readiness evidence for the pending candidate; restoration must resume
the same operation. This is a runnable acceptance fixture, not completed
physical Alloy worker or production deployment evidence.

The governed isolated Rhai pool binds the actual readiness identity to its
execution adapter. Transport revision 2 enforces that identity on the
receiving worker before guest execution and before successful smoke evidence
is returned. Reaching a replacement worker under the same mTLS endpoint
cannot stamp the old runtime fingerprint on new smoke results. Governed
composition remains process-lifetime; after changing the worker fingerprint,
restart/recompose the host with the new reviewed worker identity to register
the new pool generation. No local executor fallback is introduced. This
requires a coordinated revision 2 worker, probe, server, and node-agent
deployment; the isolation-attestation schema remains revision 1.

Authenticated
GraphQL plain/governed activation and direct/transition rollback now bind
the same direct-session operator and exact current deployment approval
through owner selection. A missing deployment policy rejects new selection,
not an exact authorized receipt. Tenant intent, deactivation and inactive
uninstall now use that same transaction-bound direct operator. A newly
effective selection (or fresh enable of the effective provider) must match
current deployment approval of its exact root and tenant-effective
dependency/sandbox closure. A tenant can withdraw a selection without an
approved replacement, or remove an inactive installation, under current
operator authority. A retained platform fallback is default-deny: an exact approved release entry
in `RUSTOK_MODULE_INITIAL_ADMISSION_POLICY_JSON` must explicitly set
`allow_platform_fallback: true` for that tenant, with current exact
verification, grant and tenant-effective sandbox policy. This is tenant-effect
approval only and grants no platform admission, activation or uninstall access. First explicit intent commits
revision two from synthetic expected revision one; exact historical receipts
retain their original revision and actor. The governed entry recovers exact
recorded activation receipts before runtime readiness lookup. The
`tenantArtifactInstallations` GraphQL inventory returns bounded tenant-owned
admission facts and decimal CAS revisions, plus active inherited Optional
platform rows (tenant intent only), exact intent and rollback predecessor facts.
These are not node-observed readiness. Finalization revalidates current direct
session/RBAC and deadline inside the owner transaction before closing the
rollback window/releasing holds. Exact receipt retries require current operator
authority. Both Leptos and Next.js use the protected GraphQL transition route.
Timeout/transport loss does not prove that a commit failed; retry the
original confirmation/key. No production rollout
or activation is inferred from successful admission.

## Server follow-up — global artifact release security API (2026-11-27)

The server now exposes the Modules owner's global release-security aggregate through
both REST and GraphQL. Operators can inspect the immutable release identity
(module slug, version, payload digest) and issue the revisioned quarantine,
clear-quarantine, and terminal revoke commands. The transports preserve the
owner's idempotency key, expected revision, policy revision, reason evidence and
actor context; the owner remains responsible for the atomic state/receipt/redacted
outbox write. The REST responses are private and non-cacheable. Revisions are
exposed as decimal strings in both transports so JavaScript clients preserve the
full unsigned 64-bit owner revision without numeric rounding.

REST contract:

- `GET /api/modules/artifact-security?moduleSlug=...&version=...&payloadDigest=...`
- `POST /api/modules/artifact-security/quarantine`
- `POST /api/modules/artifact-security/clear-quarantine`
- `POST /api/modules/artifact-security/revoke`

The three command bodies share `moduleSlug`, `version`, `payloadDigest`,
`expectedRevision` (decimal string), `policyRevision`, `reasonCode`,
`reasonDetail`, and `idempotencyKey`.

GraphQL exposes query `moduleArtifactSecurity` and mutations
`quarantineModuleArtifact`, `clearModuleArtifactQuarantine`, and
`revokeModuleArtifact`. The GraphQL `revision` and `expectedRevision`
fields are also decimal strings.

Both transports require a direct authenticated user session and the effective
modules:manage permission in the resolved tenant. Delegated and service
principals are rejected. For mutations, the host revalidates the direct
credential and current RBAC grants inside the owner transaction, taking
tenant/user/session/policy/role fences before the platform release-slug lock
and retaining them through commit. The owner rechecks the earliest direct
credential deadline immediately before both new-state and exact-replay commits,
after any slug-lock wait and all writes; expiry rolls back state, receipt and
outbox together. Exact idempotency replay also requires current authorization,
so a stale request snapshot cannot authorize a replay.
Successful commands clear the process-local effective module-policy cache
across all tenants, because the security aggregate is global to the release.
policyRevision is caller-provided audit/idempotency metadata, not an
authorization credential. reasonDetail is free-text audit evidence and is not
part of the semantic idempotency fingerprint; callers should reuse the original
command body and UUID key for retries.
The owner-side SQL execution fence remains authoritative for already-running
artifact work.

Focused source regressions cover direct-principal authorization, canonical RBAC
permission-resolution checks, tenant/actor binding, global command context, response cache
headers, owner error mapping, GraphQL field classification and OpenAPI auth
contracts. Tests, compilation and formatting were not run at the maintainer's
request.

## GraphQL system diagnostics mirror runtime authority (2026-11-27)

The tenant `sessionStats` query uses the verified Auth application clock and
the same active-session fences as the Auth session listing: tenant ownership,
non-revocation, creation time not in the future, the original 90-day absolute
lifetime cap, sliding expiry, and any explicit absolute expiry. Legacy rows
without an explicit absolute deadline are bounded by `created_at + 90 days`.

The host-global `eventsStatus.iggyMode` field reports the initialized
`EventRuntime` mode. An initialized Outbox-only runtime reports `inactive`;
the deployment setting is used only before runtime initialization. This is
diagnostic state, not proof of broker health or cross-replica readiness.

## Authenticated RBAC snapshot epoch binding

The common JWT extractor captures the existing process-local cache epoch before
resolving persisted authority and checks it before returning CurrentUser. HTTP,
GraphQL and WebSocket scopes keep that exact token; later targeted/full cache
invalidation makes matching authenticated scope lookups and captured leases
fail closed. Stripe collisions can conservatively reject unrelated actors.
Trusted grant-only scopes remain task-local. Remote delivery lag, raw SQL and
already admitted effects are not fenced; source regression unrun.

## Durable static RBAC request authority

The common extractor retains its original coherent static actor revision.
Scope-aware permission and role decisions and GraphQL root admission now
compare it with the owner read, failing closed on drift or unavailable evidence.
WebSocket revalidation compares the revision as well as effective grants.
After execution, an authenticated HTTP GraphQL query revalidates the original
scope before returning data or resolver headers. A failed observation discards
the query response. It does not erase receipts from committed mutations or
fence changes after the observation. The original ceiling is never refreshed.
Non-scope consumers and in-flight effects are separate; source regressions unrun.

Direct-session rechecks observe the tenant, account and session with one
joined read. OAuth request-scope rechecks observe client policy, registration
and any delegated consent in one read transaction (PostgreSQL repeatable read
or a SQLite read snapshot), then check the original deadline again. Initial
and later OAuth checks both reject a service registration carrying delegated
consent or authorization-code evidence. The credential observation does not
include the subsequent RBAC/module-policy reads or fence downstream writes.
Regression sources authored, not run.

### Continuous static module-policy observation

Composed JWT admissions retain the owner-issued tenant policy identity,
composition revision and availability alongside the original grant ceiling.
Scope-aware async checks re-observe those facts without the TTL cache;
drift or unavailable evidence terminally invalidates the matching scope.
Final admission and existing WebSocket lease revalidation do not bootstrap
missing composition. This is observation-based, not a commit-time fence;
undetected tenant lifecycle ABA, raw-DML continuity and sync-only consumers
remain open. Source regression authored; compilation and execution pending.

### Durable lifecycle cursor in request module authority (2026-11-27)

The host retains the Modules owner's exact optional `module.lifecycle`
cursor state (digest and monotonic sequence), plus the active composition
revision and verified manifest hash. An uncached policy observation brackets
its evaluation with composition and cursor reads; drift or unreadable evidence
fails closed. The read-only cursor port sets transaction-local tenant scope,
never inserts a cursor or locks a writer row, and distinguishes missing from
issued zero state. The original authenticated scope, including WebSocket lease
and captured clones, compares the complete owner observation. A canonical
lifecycle transition/resync ABA is detected even if the final policy digest and
grants equal those admitted earlier. Conservative invalidation is intentional
for unrelated tenant lifecycle transitions and first cursor creation.

This is not a transaction-spanning revocation fence. Raw SQL bypass of owner
transition writers or deletion/recreation of owner generations is not covered
by the sequence contract; database-level enforcement and PostgreSQL contention
verification remain open. SQLite source regressions cover read-only absence,
rollback and cursor ABA without notification; execution is pending.

### Static intent physical change witness (2026-11-27)

Migration `m20261127_000105_static_intent_authority_generation` installs a permanent per-tenant generation maintained transactionally by `tenant_modules` DML triggers. It complements, rather than changes, the lifecycle event cursor: INSERT/DELETE and changed enablement advance the witness; settings-only updates do not. SQLite additionally advances on override ID changes and rejects cross-tenant implicit REPLACE, including rowid conflicts. PostgreSQL forbids TRUNCATE of intent or witness history; both backends reject witness reset, deletion, identity replacement and overflow. Zero is the cutover baseline, not reconstructed history. No tenant FK removes witness history on deletion. RBAC uncached observations bracket policy evaluation with this owner-issued generation in addition to the lifecycle cursor and composition identity. A completed raw-DML ABA invalidates admitted scope and WebSocket leases, without event delivery. The witness is not a policy engine or event producer. DDL/privileged trigger bypass, database restore, composition raw-DML ABA and commit-time authorization fences remain distinct boundaries. Deployment must apply migrations before the new auth reader. Regression sources authored, not executed.

### DLQ replay refusal versus persistence failure (source only)

Under the tenant-scoped source lock, the HTTP replay helper explicitly checks
for an unresolved dispatch attempt before its conditional FAILED-to-PENDING
write. Only confirmed missing, stale-generation or ineligible source evidence
is a terminal command refusal. The UPDATE retains its eligibility predicates;
a zero or unexpected affected-row count after admission is a persistence
failure, including a suppressed trigger write, and must not finalize a
terminal error receipt. Roll back the source transaction, release the exact
processing receipt for retry only after confirmed outer rollback, and return
temporary unavailability. Reuse the same Idempotency-Key and generation for
that retry. The original source, generation and audit remain unchanged until
a successful atomic requeue/audit/receipt commit. Existing terminal refusals
are not rewritten; no schema or public API change. SQLite receipt-path and
PostgreSQL helper regression sources cover suppressed writes and true refusal;
compilation and runtime verification remain pending.

### Exact replay audit request authority (source only)

HTTP admission and the audit owner share the original replay request
projection (event, actor, optional client and consumed generation); its
canonical receipt hash and caller-key framing are unchanged. Audit append
requires the actual processing lease and checks operation UUID, live lease
token, tenant/scope, owner, operation and the canonical request hash before
and after INSERT using the existing receipt lock protocol. A mismatched or
expired receipt cannot authorize a new audit row through this owner API.
The caller must lock the receipt before the source and roll back the entire
owner transaction on error. Exact audit readback, source readback and receipt
completion remain in the same commit boundary. This does not authenticate
privileged direct SQL, retrofit historical audit records or change retained
receipt replay semantics; SQL guards still enforce structural witnesses,
not the authenticated actor's request hash. No migration or HTTP wire change.
The storage append API now takes the lease explicitly. SQLite regression
source covers mismatched actor, client, event, generation, tenant, operation
and lease token, followed by a successful exact append and settlement.
Compilation and runtime verification remain pending.

### Replay delivery-history preservation (source only)

Under the existing source lock, the replay owner captures the selected
source's full dispatch-attempt, route/checkpoint and consumer-receipt history,
including absent rows. PostgreSQL reserves read relation modes with NOWAIT;
SQLite uses its existing writer reservation. Each history has a separate
length-framed SHA-256 comparison witness over complete ordered row projections,
read in keyset pages of at most 256 rows. These transient witnesses bound
application memory, not total work or transaction duration, and are not
external audit proofs. No history content is logged or persisted anew.
Compare the same witness after requeue, and again after audit append and
receipt completion in the outer transaction. A mismatch fails retryably;
rollback preserves the source, generation, audit and delivery history, and
the exact receipt can be retried after confirmed rollback. Normal ACK and
attempt writers already share the source ownership fence. This guards the
selected event, not arbitrary cross-event changes by privileged triggers.
No migration or HTTP wire change. SQLite regression source injects otherwise
legal ACK writes at both mutation boundaries. PostgreSQL fixture regression
source covers nonempty histories, multiple pages and same-count rewrites.
Compilation and runtime verification remain pending.

### Live operator authority at DLQ replay settlement (source only)

HTTP replay binds the exact admitted credential (tenant, actor, principal,
session and OAuth client) and uses the existing Auth administration
transaction authority with the single required logs:manage permission.
The shared helper preserves direct, delegated-user and service credential
paths and their scope ceilings. Prepare credential time and module policy
before transaction admission; receipt admission remains an independent
short transaction. On the effect transaction acquire the tenant, OAuth app
when present, user/session or registration, module policy and role fences
before locking the processing receipt and source. Recheck the deadline and
admitted permission ceiling immediately before successful or terminal-refusal
commit. Retained success/error and admission conflicts also require current
authority before returning. Denial rolls back effects and releases any
new processing receipt for retry only after confirmed rollback; authorization
failures are not cached as business refusals. Ambiguous commit remains
resolved by subsequent receipt admission. No new HTTP wire fields or schema.
SQLite regression sources cover denial at settlement, rollback and retained
success/refusal, including a real revoked direct session. The provider reuses
existing Auth/OAuth fence code; live PostgreSQL contention and delegated/service
end-to-end execution remain unverified. No external effect or arbitrary
privileged SQL trigger is covered by this application authority guarantee.


## Iggy consumer cursor boundary

Forum Search, Product Index and Social Graph open persistent contract groups
through `EventRuntime::open_contract_consumer`. The Events runtime privately
owns the admitted Iggy connection, cursor implementation, exact ACK authority
and physical poison publication. The host retains opaque `ContractConsumer`
handles only for worker lifecycle; no raw `Arc<IggyTransport>` is published
in `ServerRuntimeContext`.

The Social Graph processor is cursor-free. It owns projection/idempotency,
semantic DLQ receipts and terminal-outcome selection. It invokes Events-owned
ACK or poison-publication callbacks only after verifying the durable owner
result and any source-retention obligation. Raw decode failures keep their
neutral exact-byte receipt-before-send-before-ACK order. No public event
envelope, REST/API contract, database schema or migration history changes.
Runtime tests are left to the repository owner as requested.

## Paused native successor boot

The dedicated `native-managed-update` command is neither ordinary startup nor
`native-managed` first installation. It rejects first-install evidence and
requires an independent signed `rustok.core_update_launch` document, exact
instance/executable, numeric PostgreSQL endpoint, and the measured database
name, OID and cluster identity. It opens only the canonical control-plane
schema with migrations disabled, then binds the current launch dispatch to
its actual PID once. Private stdout reports that boot receipt, not readiness.
Existing launch ledgers must first receive Modules migration 000327; this
command does not apply it itself.
The private pipe accepts one bounded successor worker request, or EOF. It
validates and consumes the current Modules decision in the same PID and
acknowledges that decision, not worker startup. The same PID then starts
the normal worker and application bootstrap against the remeasured target.
The installed schema is checked without migrations or first-install
provisioning. Until an independent one-use traffic decision reaches this PID, only
GET /health/live and GET /health/ready pass the gate on IPv4 loopback. After
consumption, business routes keep their regular authorization and are opened
only for the original monotonic window. The host checks the current owner
state within that window; expiry, revocation or unavailable validation closes
business routes without disabling health diagnostics. EOF closes the gate
and shuts down. While the temporary gate remains live, a separate private
handoff may name an independently issued serving lease. The app verifies
its exact PID, database, backend and worker/traffic keys, then carries the
local gate forward only on newer live owner generations. An expired or
withdrawn gate cannot reopen. There is still no external ingress, Active
acknowledgement or stock update orchestration in this mode.

### Optional exact Product Search pilot

Normal deployments omit `rustok.search.product_catalog_pilot`. To select a
single explicit embedded scope in a local or staging Full host, put the
following under the server's `settings` object (substitute the fixture's
actual IDs, exact current Channel slug and enabled locale):

```yaml
rustok:
  search:
    product_catalog_pilot:
      tenant_id: "00000000-0000-0000-0000-000000000001"
      channel_id: "00000000-0000-0000-0000-000000000002"
      channel_slug: "beta"
      locale: "en"
  events:
    sales_channel_index_refresh_enabled: true
```

This selection requires PostgreSQL, the embedded Product owner with Pricing,
Inventory and Taxonomy, public Commerce and the Channel/Search modules;
deploy with the durable Outbox, Search indexing, and Search rate limiting.
Split, registry-only, and broker profiles are not part of this pilot.
Before serving, the first enrollment builds one complete named scope in a
transaction, at most 512 visible Products and at most 30 seconds; failure
does not publish a partial index or an empty success. A completed enrollment
is reused at restart. Requests still recheck the live owners and refuse
stale copies, and the configured listener refreshes only this tenant,
Channel and locale. A different or renamed scope requires a matching host
configuration. Neither the server setting nor the UI parameter replaces
mixed-source Search. The pilot UI is selected explicitly with
`?scope=catalog` on the Search page.

The host integration test applies the full PostgreSQL migrations, boots the
normal application router, compares GraphQL with the Leptos server
function and checks the rendered Leptos page. It also removes a stored
copy to check that neither transport returns a partial or empty success. Use a disposable PostgreSQL instance
for `RUSTOK_MIGRATION_SMOKE_ADMIN_URL` and an empty temporary instance root:

```sh
RUSTOK_INSTANCE_ROOT="$(mktemp -d)" \
  cargo test --locked -p rustok-server --no-default-features \
    --features mod-commerce,embed-storefront --test product_search_pilot_host_postgres \
    -- --ignored --exact full_host_mounts_exact_product_search_over_both_transports
```

By default this exercises Leptos server rendering, not browser hydration.
Set `RUSTOK_PRODUCT_SEARCH_PILOT_NEXT_BROWSER=1` on the same command to
include the Next.js storefront. Install the frontend dependencies and
Playwright Chromium beforehand, or set `PLAYWRIGHT_CHROMIUM_EXECUTABLE`
to an installed Chromium binary. The test starts Next.js and the real
server on loopback ports, uses the fixture's Web Channel target and checks
that selected axis values belong to the same real SKU. An impossible pair
is empty, with working alternative facets; a missing copy is unavailable.
The browser fixture raises only its general HTTP burst allowance for
back-to-back page loads from one loopback client. Search's own quota and
all deployed defaults stay unchanged.


The Product Search pilot and owned recovery email acceptance PostgreSQL
fixtures use the shared exclusive database supervisor. The optional Next
browser has registered interactive pipes and explicit descendant/HTTP
listener completion; the host and Events workers require shutdown proof
before database removal. Externally prepared Events databases remain
borrowed, validated and never dropped. Heavy server, browser and SMTP
acceptance execution remains a maintainer gate.
