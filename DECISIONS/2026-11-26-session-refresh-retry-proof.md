# Proof-bound direct session refresh recovery

- Date: 2026-11-26
- Decision status: Accepted
- Implementation status: In progress
- Owners: platform / auth
- Extends: None
- Supersedes: [Direct session refresh history](./2026-11-25-session-refresh-history.md)
- Superseded by: None

## Context

Hash-only rotation history detects theft but cannot recover a committed
successor when the response is lost. Returning that successor to anyone
presenting the previous bearer token would turn the concurrency grace into
an additional theft window. Direct first-party clients may supply the secret
`x-rustok-refresh-retry-key` header: exactly one 64-character lowercase hex
encoding of a nonzero 256-bit secret, independently CSPRNG-generated
or pseudorandomly derived from an independently CSPRNG-generated client
seed using a purpose-separated PRF, available before the attempt. The client must never reuse the key for a
different rotation or send it to a different service. It is not the public
Idempotency-Key header and must never be logged.

Auth derives a 256-bit opaque successor using HMAC-SHA256 with the existing
HKDF-SHA256 independent host MAC root and a new closed purpose,
`session-refresh-retry`. The fixed 64-byte payload is tenant UUID bytes,
session UUID bytes, then the decoded retry key. The initial login credential
and rotations without a retry key remain OS-CSPRNG-generated. The latter
are deliberately non-recoverable, not a fallback for an incorrect proof.
JWT signing and verification remain purpose-key pinned; access supports the
configured RS256 or ES256 algorithm under the [per-key access JWT ADR](./2026-12-08-access-jwt-key-algorithms.md).

## Decision

Authorize retry of a committed direct refresh only with proof of the exact original attempt.
Ordinary bearer possession cannot recover a successor.

## Sources of truth and ownership

The session row is the tenant, subject, current digest, revocation and expiry
authority. The immutable session-owned history contains the outgoing digest
and its rotation timestamp, linked with delete cascade. No new persistence,
raw credential, raw proof, encrypted credential or per-process result cache
is required. The previous-token projection remains for last-rotation lookup
and logout, not independent replay authority.

Under the tenant-scoped user-before-session locks, revalidate the current
subject, email-verification policy, active session and original absolute
90-day cap. On rotation, record the outgoing digest and replace the current
digest in one transaction. Never reissue a candidate digest already present
in history.

A replay of a historical digest outside its exclusive 30-second grace
(including missing timestamps) revokes the live lineage durably when the
checked clock supports that decision. Future rotation evidence is
inconclusive and fails without revocation, per the clock extension below.
Within grace, recovery is allowed only when the presented digest is the
immediately preceding one and the derived successor digest equals the
currently persisted digest. All other historical requests conflict without
revoking a live session during grace. The same operation may also present
the current credential when a Set-Cookie was applied before the response
body was lost; the matching derived digest and last history timestamp
recognize it during the same window. Outside that window a matching current
credential with its already-used key conflicts, without revoking the valid
session. Revoked or expired sessions never recover. Unknown credentials and
cross-tenant lookups fail closed. Store and issuance failures propagate.

Recovery rechecks immutable rotation evidence after history lookup, before
signing, before commit preparation and after commit. A retry admitted within
grace that outlasts the window conflicts without revoking the lineage; a new
historical presentation outside grace still revokes it, provided fresh
application DB and live credential-clock observations support that decision.
A future rotation timestamp is inconclusive, not theft evidence, and cannot
revoke the live lineage. Both refresh and exact signed access lifetimes are
checked before commit and recomputed at response preparation. The server refuses a
recovery result outside grace at its final response preparation boundary;
network delivery may still be delayed. The remaining refresh lifetime is
recomputed after commit, so a committed rotation can return an expiry error
if commit consumed the remaining lifetime. Recovery returns the identical
refresh credential, without a second history
insert, sliding expiry extension or change to rotation time. It signs a
fresh access JWT with the currently authorized role and permissions, rather
than reproducing stale access claims or the old signing key. Direct access
issuance, including login, rotation and recovery, carries a fresh non-nil
`direct_nonce`: identical session, signing key and NumericDate `iat`/`exp`
cannot repeat a bearer, even when retry recovery returns the same refresh
credential. OAuth `jti` remains separate durable registration; the nonce is
not a replay key or a persisted credential. This is idempotent session state,
not byte-identical HTTP response replay. See the [canonical JWT claims ADR](./2026-11-25-jwt-canonical-claims.md)
for the nonce-less direct bearer cutover.

Raw REST refresh and GraphQL HTTP refresh mutations accept the same
optional secret header. A malformed or repeated header is a bad request,
not permission to rotate without proof. The cookie endpoint derives its
proof from its Auth-issued envelope and rejects a caller-supplied proof;
it retains the existing CSRF header requirement. Unrecoverable concurrency conflicts remain
REST 409 and GraphQL CONFLICT rather than an authentication failure. No
OAuth token-family semantics are changed.

## Concurrency, deployment and limitations

All replicas must share the same validated independent host MAC root and
use the same owner database. Deploy the host changes together; an earlier
randomly generated successor cannot be reconstructed and still conflicts.
Retain the existing history migration and backfill; overwritten
pre-migration history cannot be recreated. No database migration is added.
Do not rotate the independent host root across in-flight recovery windows;
root rotation and session-store rollback remain separately governed work.

Clients must retain the secret and presented credential (or cookie) until
the response is known, retry only the same operation during grace, and
discard the proof after resolution. A new operation uses a fresh key.
For the cookie-session REST transport, Auth issues one canonical HttpOnly
`token.seed` envelope. Login and registration sample the independent
256-bit seed before mutation. Each cookie refresh derives an HMAC-SHA256
proof under that seed over the fixed purpose
`rustok/auth/cookie-refresh-retry` followed by NUL, tenant UUID bytes, and
the fixed-width lowercase hex presented token. The same envelope produces
the same proof on every replica; only the token component rotates. No
secret is exposed to browser JavaScript or a JSON response. This supersedes
Next Admin's BFF-local seed/proof calculation: the BFF now relays the exact
Auth envelope unchanged, verifies seed continuity and retries one ambiguous
upstream outcome. Cookie logout validates the complete envelope, then
revokes using the bare token; only actual absence counts as no cookie.
Successful issuance and rotation publish the durable refresh deadline as an
absolute cookie `Expires`; the Next Admin relay preserves that date
unchanged. Cookie deletion uses `Max-Age=0`. Cookie mutation responses use
no-store. Bare cookie credentials are
rejected and require coordinated revocation and fresh sign-in.

The direct Leptos CSR transport uses the browser's origin-wide exclusive
Web Lock for login/register/refresh/logout, including the complete response
body and at most one ambiguous refresh retry. Lock admission is bounded
by a 25-second AbortSignal, network operations by a 10-second AbortSignal.
The browser must support secure-context Web Locks and AbortSignal.timeout;
otherwise mutation fails before network I/O. Fetch uses same-origin mode
and credentials, no-store, and redirect:error. If the original cookie
remains installed, a retry within grace recovers the same successor; if
the new cookie was applied already, a fresh proof is derived for that
generation. This does not serialize unrelated scripts, other clients,
SSR navigation or arbitrary delayed delivery after a document is destroyed.
The shared Leptos provider now holds that same origin lock across its full
transition in both CSR and hydrate. A non-secret start/end epoch fences
queued intents and verified memory projections. Foreign epoch notifications invalidate the usable provider projection; stale
refresh/logout/current-user intents are refused instead of adopting the new
identity. A settled same-chain refresh permits a new owner-revalidated observation
of the peer's previously verified identity, not replay of the stale intent. Low-level transport calls share the
network fence but do not carry a provider's intent. See the [client
boundary ADR](./2026-11-13-auth-owned-client-ffa-boundary.md). Server-side
expected-lineage admission is implemented below; late noncooperating delivery remains open.

The Leptos native/SSR BFF uses the same strategy with its own purpose
`rustok/leptos-bff/refresh-retry` followed by NUL, the tenant bytes, NUL,
and the fixed-width hex bearer. Its typed, non-serializable envelope is
`tenant.token.seed`; a new login generates the seed before I/O. The BFF
marks the proof sensitive and forbids redirects. Admin SSR and native auth
functions share the same exchange; middleware does not exchange before
an Auth server function or override its cookie mutation. Access expiry
must not initiate refresh-session revocation.
The seed is transmitted only in the protected HttpOnly cookie envelope
and trusted server-side memory, never in client-readable storage or logs.
A stolen bearer token alone cannot recover the committed successor; theft of
both bearer and proof is still credential compromise. This is not
sender-constrained authentication. TLS, client storage discipline, avoiding
header logging and normal credential revocation remain required. Client integration across standalone Storefront runtime/tenant-policy
composition, Next Storefront and other native paths, mounted browser/BFF/
cross-replica verification, generated API header documentation, and
failure-injection verification remain pending. Mobile raw GraphQL refresh
sends the secret proof and, when a direct access projection is available, the
expected session ID; it rejects a different tenant, subject or session without
retry. Opaque credential-only callers omit the optional header; malformed
JWT-shaped projections fail before I/O. Without a proof-bearing client, a
lost response is not recoverable.

## Embedded Admin cross-replica evidence (2026-12-22)

The opt-in generated protected records profile ran two independent native
processes on one PostgreSQL 18.7 database and keyring. A lost committed
SSR GET response was modeled by retaining the old HttpOnly envelope; the
second process returned the exact committed successor, freshly rendered
private markers and owner data. A native BFF POST refresh retry in the
reverse process order returned the same successor, same session lineage
and active Auth projection. The subsequent unchanged single-origin
Chromium matrix passed (1/1 total). No credential was logged. This proves
exact same-build HTTP/BFF recovery, not arbitrary late cookie delivery,
browser-process routing/failover, other clients or mixed-version rollouts.

## Invariants

A matching retry returns the committed result without another rotation, extending expiry, or
altering immutable history.

## Non-goals

The direct-browser proof does not authorize OAuth grants or general recovery of arbitrary
session credentials.

## Data, transaction, and concurrency boundary

Resolve and lock the exact session and witness rows before mutation. Record the successor and
its evidence in the same owner transaction.

## Context dimensions

Bind tenant, subject, session, credential lineage, request attempt and proof lifetime.

## Events and projections

The immutable history identifies a prior rotation. It cannot create a new credential or
authorize an unrelated session.

## Failure semantics

Missing or mismatched proof denies recovery. Ambiguous or revoked session authority fails
closed.

## Migration and cutover

Deploy proof-aware readers and writers together after the applicable session evidence
migrations.

## Alternatives considered

Returning the successor to anyone who presents the previous bearer turns the concurrency grace
into credential recovery.

## Verification

Source regressions cover canonical singleton admission, domain and session
separation, lost response with old/new cookie, wrong/missing proof,
unchanged persisted deadline/history, key reuse, and post-grace revocation.
The JWT regression freezes signing time to prove distinct direct bearers and
nonces; the lifecycle regression tracks them across login, rotation, both
recovery presentations and a subsequent operation. Run scoped Auth and server
checks, mounted REST and GraphQL request/error
mapping, PostgreSQL concurrency and history retention, cross-replica
lost-response injection, client storage/header redaction and API reference
verification. Compilation and runtime checks are not yet executed.

## Expected session lineage admission

Raw REST refresh/logout, cookie REST refresh/logout and GraphQL HTTP refresh
accept the optional singleton `x-rustok-expected-session-id` header, exactly
one canonical lowercase hyphenated non-nil UUID. The ID is a consistency
precondition, not a credential or a source of authority. Omission represents
explicit credential-only operation or startup discovery without a projected
session. Malformed/duplicate values are rejected, not treated as omission.
The tenant-scoped credential must resolve the expected lineage before
rotation, recovery or historical-reuse revocation. Logout locks the expected
tenant row and requires a matching current, previous or retained historical
digest; an already expired/revoked matching lineage is idempotent in the cookie
transport. A mismatched or missing credential with an expected logout ID is
a conflict and cannot produce a clearing cookie. Existing token-only logout
retains its current/previous digest contract at the routing snapshot. The
current and previous digest lookup uses one statement. If an admitted
digest moves into older history before the user/session locks are acquired,
logout must revalidate that digest against the exact locked lineage and
revoke it, rather than misclassifying the in-flight request as absent.
A new token-only request presenting an already older digest remains invalid.
The routing snapshot is never sufficient authority without the locked check.

Leptos provider renewal/logout with a retained session sends the ID from the
access projection through CSR and hydrate; a malformed projected ID fails
before I/O. The hydrate BFF forwards the same precondition to Auth and checks
the refresh response before persisting its cookie. Next Admin binds Auth.js
identity to the direct session ID from the Auth-issued response and requires
it for backend refresh/logout. Its fast GraphQL path and refreshed access
projection compare tenant, subject and session ID, and 409 is not automatically
retryable. Mobile raw GraphQL refresh uses the same optional precondition from
its direct access projection and checks tenant, subject and session in the
response; it does not authenticate decoded claims. Queued mobile session reads
and HTTP 401 recovery re-observe the current session after an older operation
instead of inheriting its stale result or failure; a replacement can read or
refresh independently, while a still-current uncertain refresh claim remains
pinned. Mobile GraphQL sign-out sends the selected session's explicit bearer,
not a different static host-client bearer. GraphQL sign-out with an explicit
authenticated session remains bound to the validated server principal. Old
Auth.js identities missing the ID must sign in again. No new persisted
credential or cryptographic scheme.

The precondition does not authenticate decoded JWT claims; the Auth server
still validates signatures, live state and authorization. It does not bind
startup discovery to an identity not yet observed, order browser Set-Cookie
delivery, or carry arbitrary queued domain intents through a change of Auth.js
identity. Next Admin owns explicit sign-out admission rather than relying
on an Auth.js event, as described below.

## Confirmed Next Admin logout

The credentials-only Next Admin catch-all admits a closed set of Auth.js
actions. The generic signout action is never forwarded: GET is rejected;
POST must present an exact same-origin Origin and the canonical
`x-rustok-expected-session-id` captured from the displayed Auth.js identity.
The host compares the ID against its authenticated identity, requires the
canonical refresh envelope and resolved tenant UUID, and forwards the
precondition to the Auth owner. A missing, malformed, conflicting or
unconfirmed credential does not confirm logout or clear cookies.

Only after the owner confirms revocation does the host invoke its private
Auth.js server sign-out helper, then clear the Rustok cookies in the same
response. Success requires explicit confirmation, not an arbitrary redirect
or empty 2xx. No sign-out event owns revocation; no second client-side
Auth.js signout request is made. Header/sidebar and post-credential-change
UI use the shared confirmed logout transport, report failures separately
from already committed credential changes, and navigate only on confirmation.
Rejected login never clears an unrelated existing session; compensation
targets only the newly issued lineage.

This ordering permits a same-lineage retry after an ambiguous upstream
revocation while both credentials remain present. It does not provide an
atomic transaction spanning backend revocation, framework cookies and
browser delivery. Cleanup failures after revocation, complete/partial
response loss, simultaneous login/logout, expired Auth.js identity with a
remaining Rustok cookie, and noncooperating delayed Set-Cookie responses
remain mounted verification or recovery gates. Explicit sign-out does not
prevent normal Auth.js expiry or guarantee cross-tab projection convergence.

## Shared SSR snapshot admission

Admin and Storefront use one Auth UI host-side exchange/response contract.
Admin cookie scope remains intentional. Storefront requires an independently
resolved tenant slug and UUID before exchanging a cookie, uses that UUID at
the owner endpoint and compares the direct access projection to tenant and
subject. Missing or foreign scope, malformed or duplicate cookies and
explicit Authorization never fall back to ambient credentials. Both Storefront
SSR render branches mount the provider under the request Owner; no cookie
seed is serialized. Only document routes consume the cookie; static resources,
feeds, HEAD and speculative fetches do not. Admin retains explicit cookie
consumers for native functions and Page Builder. Credential-bearing Storefront
documents reject conditional revalidation and are private/no-store; document
responses vary by Cookie/Authorization. The shared helper gives explicit
handler cookie transitions precedence. Standalone runtime composition and
late response ordering remain open; no backend principal is fabricated.

## Exact session lock routing (2026-11-27)

Refresh uses the observed session ID after the user fence instead of locking
by a potentially reassigned digest. Read history after the exact session lock.
Both refresh-token and ID logout locate without a child lock, acquire the
tenant user, then re-read the same session and prove the digest for
credential logout. GraphQL ID logout first binds the exact admitted host
direct-session scope and carries its actor; the observed session cannot
select a different user. Both paths use the same transactional revocation
timestamp and logout event. No broader lookup is permitted after the user
lock. After admission, ID logout does not reapply expiry, recovery revision
or tenant/user active gates to this security-reducing transition.
PostgreSQL exact session row acquisition first reserves the UPDATE relation
mode with NOWAIT. History reads under the session fence reserve ACCESS
SHARE NOWAIT, and only fresh rotation reserves ROW EXCLUSIVE NOWAIT before
inserting history and resampling the transition timestamp. A conflicting
maintenance relation lock aborts rather than waiting with domain locks.
Recovery and replay cleanup do not need history write mode. Rotation
updates last_used_at and updated_at to the checked history timestamp;
replay revocation updates revoked_at and updated_at together. Source
contention and metadata regressions are unrun.

Known expired credentials still revoke; revoked/unknown behavior and the
expected-ID history retry contract remain unchanged. SQLite lock-order probe
source extended; runtime and PostgreSQL contention remain unverified.

Platform migration 000010 adds PostgreSQL nonblocking session tenant/user FK
and history session parent guards. History INSERT/UPDATE/DELETE retain the
session parent if present; the session delete cascade still removes its
history. Missing insert parents reject and late contention is 55P03, requiring
a fresh transaction. Metadata-only session writes do not acquire new parent
locks. SQLite retains its single writer and existing FK. This is a lock-order
fence, not a complete direct-SQL history immutability or tenant-integrity
contract; PostgreSQL test source is unrun.

## Durable evidence integrity (2026-11-27)

Platform migration 000011 enforces immutable session ID, tenant, user and
creation time. PostgreSQL adds the scoped user FK, reusing the Auth composite
identity index; SQLite uses equivalent insert/parent-move guards. History
updates and independent deletion while the parent exists are forbidden;
PostgreSQL TRUNCATE and SQLite replacement of existing session/history rows
are denied. The existing session FK cascade still deletes history with its
parent. Existing inconsistent session identities stop cutover without silent
repair. This is ordinary DML protection, not authorization of parent deletion
or protection against privileged DDL. Source regression tests and explicit
isolated history-aging fixtures are unrun.

Auth migration 000014 adds a permanent session UUID birth witness without
a foreign key to sessions. Cleanup cannot release that UUID, and a rolled
back creation consumes no witness. The same migration permanently claims
current and retained historical session digests and prevents terminal
revocation timestamp changes. Retention continues to remove session/history
rows without removing consumed identity witnesses. Source regressions unrun.

## Session rotation effect integrity (2026-12-01)

Auth migration `m20261201_000002_guard_session_rotation_effect` adds portable
update-side guards to the existing session/digest/history constraints.
A digest change requires matching outgoing history for the same session,
the previous digest and the same rotation timestamp; the predecessor must
be unrevoked, its recorded lifetime must contain that timestamp, and the
successor deadline must not exceed the absolute lineage cap. Rotation
timestamps agree with last_used_at and updated_at. Without digest rotation,
expiry may only shorten for a live session, and predecessor projection may
not change except clearing the digest during first revocation. Revoked
sessions cannot rotate or alter their sliding expiry. Recovery remains a
no-op. PostgreSQL takes history ACCESS SHARE NOWAIT for the integrity check;
SQLite uses normalized date comparison and refuses ambiguous changed expiry.

This is a structural update guard, not an independent time or authorization
source. It neither validates arbitrary history inserts nor authenticates a
SQL-supplied timestamp as current; the verified application clock remains
the admission authority. Existing rows are not rewritten or silently
repaired. Legacy projection validation, restricting history births and
retention verification remain separate work. Migration downgrade is refused;
SQLite/PostgreSQL source regressions are unrun.

## History birth authority (2026-12-01)

Auth migration `m20261201_000003_own_session_history_birth` supersedes the
application-insert portion of the preceding rotation contract. The exact
session digest UPDATE is the sole ordinary source of new history; its
AFTER UPDATE trigger emits the outgoing digest and the checked predecessor
timestamp. History birth must match the installed projection, and a new
session may not claim any predecessor. Cutover locks both tables, rejects
overlap between current and retained history digests and missing/mismatched
previous projections. Existing unprojected historical rows cannot be
authenticated retroactively; no automatic deletion or repair is performed.

History emission failure aborts the UPDATE and its digest witness; a
rolled-back rotation consumes no new history. PostgreSQL uses NOWAIT
relation/parent fences; SQLite asserts the emitted effect in the same
statement, including under outer conflict policies. The prior expiry,
terminal-state and projection guards remain. Stop older refresh writers
before migrating and deploy the matching host before resuming traffic.
Follow-up migration `m20261201_000004_validate_session_history_witnesses` checks
that each retained historical digest has its session parent and permanent
session-digest witness, and that each current digest is witnessed. Missing
evidence stops cutover; it is not backfilled from untrusted history. The
existing witness is unscoped and does not attest historical ownership.
Finish both migrations before reopening refresh traffic. Downgrade is
refused. This is not a trusted wall-clock or SQL authorization boundary.
Source regressions authored, unrun.

## Consequences

Clients can retry a lost response without making another security-sensitive rotation.
