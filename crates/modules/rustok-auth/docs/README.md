# `rustok-auth` Documentation

`OAuthAppTranslationLifecycle` serializes as `active` or `archived`, matching
its canonical persisted spelling. Host translation snapshots consume this owner
type directly rather than defining another lifecycle enum.

`rustok-auth` is the core authentication module of the platform. It holds JWT lifecycle,
The `AuthLifecycleContext` carries the trusted optional `AuthPrincipalKind` classification; lifecycle self-service operations that depend on a direct user session must reject delegated OAuth and service principals rather than deriving principal kind from transport fields.
credential hashing, refresh/reset/invite/email-verification/email-change token flows and
runtime RBAC surface `users:*`.

Auth lifecycle GraphQL (`AuthQuery`, `AuthMutation`) and OAuth GraphQL (`OAuthQuery`,
`OAuthMutation`) are owner-owned by `rustok-auth` behind the `graphql` feature. `apps/server`
only implements `AuthLifecyclePort`, `UserAdminMutationPort`, and `OAuthAdminPort` providers over
the persisted lifecycle/OAuth/email services and registers the corresponding runtimes.
Auth, OAuth and users REST request/response DTOs for login, registration, refresh/logout,
invite/reset, email verification, profile/password, sessions, user list/detail, token,
authorize/consent, browser-session and revocation flows live in `rustok-auth::rest`; the server
controller modules re-export or import those owner DTOs only for OpenAPI/route compatibility.

## Public mobile OAuth and delegated credential retirement

Manual mobile OAuth registration never allocates, hashes, or returns a client
secret. Its GraphQL creation result has a nullable `clientSecret`; confidential
manual clients still receive it once and rotation remains non-null. Both admin
clients use a reverse-domain callback example for mobile. The Auth migration
removes unused mobile hashes and prevents new ones. Stop old mobile registration
writers before applying the migration; existing mobile PKCE credentials do not
depend on those hashes.

Manual and manifest OAuth client creation confirm the exact stored app,
its initial source copy, and its matching translation journal entry on the
same transaction before returning success. A changed or missing row rolls
back creation along with any earlier app created in that tenant reconciliation.

Manual and manifest OAuth policy updates verify the persisted app and the
exact credential retirement after the owner writes. Redirect, scope, grant,
and permission changes retire outstanding tokens, codes and consent; an
equivalent policy or copy-only edit does not. Manual policy changes and
first-party manifest policy changes or reactivations corroborate host UTC
under the app and credential locks and use one instant for the app update and
credential retirement. If that observation is unavailable, neither effect
commits. A first-party resync with identical app state and English source
copy leaves both rows unchanged and does not append a translation journal entry.
Existing first-party apps journal only actual source-copy or lifecycle changes.
Copy-only writes and explicit revocation do not require a separate security
timestamp in the app owner; authenticated callers still enforce their normal
admission checks. App
deactivation and manifest reactivation publish the resulting lifecycle to
the Translation change journal in the same transaction, without changing
the copy revision solely because of a lifecycle transition.

Secret rotation retires service tokens for first-party apps, but preserves
their public PKCE tokens. Service and third-party app rotation retires all
existing token registrations for that client; pending codes and consents are
unchanged. Both the new secret hash and the exact token revocation scope must
settle under the app lock, in one transaction, before returning plaintext.
Both admin adapters require the selected app ID and a nonblank secret before
revealing a rotation receipt. An unconfirmed write is not replayed; the
plaintext cannot be recovered from the stored hash.

An effective account-status transition, including reactivation, revokes old
direct sessions and delegated OAuth credentials. A user role replacement retires
the user's delegated access/refresh tokens and pending authorization codes
without signing out direct sessions. A static permission change through the
role administration mutation retires the same credentials for members of the
locked tenant role in the grant transaction, before generation settlement. A
failed retirement aborts the owner change; exact role/grant replays do not
retire credentials. Existing consent is not removed by these role changes.

## Failed-login settlement

The failed-attempt writer accepts only the active identity with the same
mailbox, recovery revision and password hash as the original lookup.
PostgreSQL lockout deadlines are normalized to the persisted microsecond
precision before the write and verification. An attempt against an obsolete
identity does not update the current account's lockout counters.

## Account creation settlement

The transactional runtime account-creation path verifies the final account and
exact role after writing the registration event. Inconsistent account or
membership state aborts the transaction instead of returning a stale account.

## Account recovery settlement

Confirming password-reset or email-verification proofs and creating or
confirming an email change require the active tenant row before any user lock.
Losing admission does not consume the proof. Password replacement and mailbox
confirmation recheck the persisted account, session, delegated OAuth, and
pending email-change effects after their event write. A missing effect rolls
back the whole change rather than publishing a partial recovery result.
Email-change challenge issuance also re-reads the exact stored proof before
committing; a failed replacement preserves the earlier challenge. The
best-effort mail dispatcher observes tenant activation along with the proof's
account state before handing recovery mail to a provider. It does not hold
locks across delivery; confirmation remains the final authority.

## Identity email admission

New or changed identity email addresses use `normalize_email`, which trims
surrounding whitespace, lowercases the address and delegates basic syntax to
`rustok_core::utils::is_valid_email`. Empty dot-separated mailbox atoms or
DNS labels, leading/trailing label hyphens and overlong ASCII DNS labels
are rejected before persistence. The existing address and local-part byte
limits still apply. Syntax admission does not prove mailbox ownership;
email verification remains a separate lifecycle operation. Existing stored
identities are not rewritten by this validation change.

## Argon2 verification resource admission

Stored PHC parameters are inputs to Argon2 verification, not trusted
issuance configuration. Before invoking Argon2, the shared credential
owner rejects PHC strings longer than 512 bytes, unsupported algorithms or
versions, absent salt/digest, invalid parameters, and costs outside these
per-verification limits:

- memory: 65,536 KiB (64 MiB);
- iterations: 6;
- lanes: 4;
- memory × iterations: 262,144 KiB-passes (256 MiB-passes), computed in u64.

These are fixed admission ceilings, not recommended issuance settings or a
measured CPU-time guarantee. The current Argon2id defaults remain unchanged;
a compile-time assertion keeps their cost inside the verifier budget.
Supported legacy Argon2 variants and versions remain verifiable within the
budget. Successful login also upgrades hashes whose decoded salt or digest
is shorter than the issuance defaults (16 and 32 bytes respectively), even
when their cost parameters already meet the target. Verification admission is
unchanged; OAuth client secrets retain their explicit rotation lifecycle.
The same parser feeds the login rehash/timing-mask decision: rejected hashes fail verification
without Argon2 work and are eligible for the existing fixed-cost dummy check.
This does not make all accepted legacy costs constant-time.

Both account passwords and stored OAuth client-secret hashes use this
boundary. Imported or manually provisioned hashes outside the budget must
be replaced through the password-reset or client-secret rotation flow, not
edited in place; no database or wire-format migration is needed. Source
regressions cover individual/combined limits, malformed/incomplete hashes,
legacy verification and host timing-mask classification; unrun.

### Process-wide credential work admission

The Auth owner shares one four-slot budget across sync and async password
hashing, verification, login rehash, dummy work, OAuth secrets and bootstrap.
At the per-job memory ceiling this admits up to 256 MiB of Argon2 working
memory, excluding runtime/allocator overhead. Synchronous helpers fail fast;
async helpers admit at most 32 additional waiters for up to two seconds,
then submit work to the blocking pool only after acquiring a running slot.
A ready acquisition observed at or after the original monotonic queue
deadline is rejected even if the semaphore future wins over the timeout.
Both permits are released in this case, and no blocking work is submitted.
The waiting permit is dropped on timeout or cancellation. The running
permit is moved into the blocking closure and survives cancellation of
the awaiting request until the closure exits, including unwind. Admission
timeout does not impose a deadline on an already admitted computation or
the runtime blocking pool's scheduling. Malformed verifier inputs are
rejected before acquiring a slot.

Saturation is `AuthError::CredentialWorkUnavailable`, not a password
mismatch or failed-login counter increment. The direct REST lifecycle
maps it to HTTP 503 with Retry-After; OAuth client authentication at both
the token and RFC 7009 revocation endpoints returns 503 temporarily_unavailable
rather than invalid_client. A completed negative verification still returns
401 invalid_client; other execution failures remain server failures and neither
execution failure advertises a Basic authentication challenge. GraphQL/admin adapters retain their
existing internal-error envelopes. Cold dummy initialization publishes a
completed hash only, avoiding blocking on Argon2 under the OnceCell
initialization lock; the host prewarms it at startup. Bootstrap also
uses the async owner path rather than blocking its runtime thread.

This is a fixed per-process cap, not a per-tenant or cluster scheduler,
and it does not certify constant-time behavior, wall-clock CPU time or
aggregate deployment memory. Synchronous callers must handle overload
(including highly parallel test fixtures). Source regressions cover
queue saturation, timeout, cancellation and worker failure; unrun.

## Purpose

- keep auth domain logic outside `apps/server`;
- publish the canonical runtime entry type `AuthModule`;
- provide the platform with a unified contract for tokens, claims and credential helpers.

## Scope

- auth configuration, complete RS256 keyring-document validation, and host policy assembly/validation;
- encode/decode helpers for access/reset/invite/email-verification token flows; self-service email changes use 256-bit random one-time tokens stored only as SHA-256 digests; JWT encoders reject TTL values that cannot be represented safely as a checked `chrono` duration;
- password hashing, password verification and refresh-token helpers; refresh-token generation uses the OS RNG and propagates RNG failures as a typed `AuthError::RefreshTokenGenerationFailed` instead of panicking;
- auth-owned migrations, including tenant-scoped one-time email-change challenges with unique pending mailbox reservations and database-enforced `(tenant_id, user_id)` integrity (composite FK on PostgreSQL; insert/update and parent-move triggers on SQLite);
- auth-owned auth/OAuth/users REST DTO/OpenAPI schema surface in `rest.rs`, with host controllers
  limited to transport extraction, persistence adapters and response mapping;
- publication of permission surface `users:*` via `AUTH_USER_PERMISSIONS` and `RusToKModule::permissions()`.
- typed application boundaries `UserAdminMutationPort` and `OAuthAdminPort` for admin commands, OAuth reads and consent lifecycle without module crate dependency on host transport;
- `AuthUserBackfillDbReader` implements a tenant-scoped identity projection with a strict `1..=500` batch bound, checked SQL-limit conversion, deterministic `created_at,id` ordering, and redacted storage/row-read errors for owner-owned profile backfill.
- `AuthUserBootstrapDbWriter` owns tenant-scoped idempotent identity provisioning for installer workflows; it normalizes and looks up email before create-only name/password validation, uses the shared `lock_active_auth_tenant` fence before returning an existing identity or inserting a new one, and keeps identity+RBAC in the caller-owned transaction. The explicit `email_verified` bootstrap input is reserved for operator-attested privileged seed identities; ordinary identities remain unverified. Supported backends are `Postgres`/`Sqlite`, and unsupported backends fail closed.
- owner-owned OAuth GraphQL query/mutation/types behind `graphql` feature; `apps/server` only implements the runtime port over the DB and connects roots into the common schema;
- self-service email change is exposed through `AuthLifecyclePort` and Auth GraphQL; request reauthenticates the direct user with the current password, and challenge lifetime starts after the locked issuance checks and cleanup, and issuance rejects an expired proving session or challenge before commit; confirmation consumes a short-lived SHA-256-digested opaque token before atomically updating the verified address and revoking other sessions/delegated grants;
- browser OAuth authorization is a host transport flow: cookie-authenticated GET requests are side-effect-free and always render a short-lived HMAC-CSRF confirmation form, even when prior consent exists or the app type does not require consent. Authorization codes are issued only after the CSRF-validated POST; explicit non-ambient Authorization-header requests may retain the pre-authorized fast path.

OAuth persistence is tenant-composite rather than a set of independent foreign
keys. PostgreSQL requires each token, authorization code, and consent to reference
an app and optional/required user in the same tenant; invite-consumption user
links enforce the same rule while retaining their delete-to-null audit semantics.
SQLite uses equivalent
insert/update and parent-tenant-move triggers for local and test profiles. The
forward migration rejects pre-existing cross-tenant relations instead of deleting
security evidence. Server consent reads and revocations include `tenant_id` in the
database predicate as an independent application-layer boundary.

OAuth credential tables deliberately do not use PostgreSQL tenant RLS because the
unauthenticated OAuth protocol must resolve an application from globally unique
`client_id` before a tenant context exists. That exception is limited to OAuth
protocol persistence: tenant-composite database constraints, tenant-qualified
application reads after resolution, active-app checks, grants, scopes, consent,
user state, and session state remain fail-closed boundaries.

The HTTP token endpoint calls the hardened `OAuthTokenService` directly. Authorization
codes and refresh tokens are consumed with compare-and-set updates in the same
transaction that persists a replacement refresh token. The former controller-local
and `OAuthAppService` token issuance paths have been deleted, so router middleware
ordering cannot re-enable a non-transactional replay path.

Administrative custom-role provisioning now validates both request-bound and
current persisted delegation under actor, module-policy and ordered role-grant
fences, then uses the same direct role creation path as invitation acceptance.
The target account has no temporary Customer membership; metadata, localized
values and response projection stay inside the transaction. Existing-account
role replacement retains its separate continuity checks. Built-in admin
provisioning still uses its previous request-authority contract. Source
regression unrun; PostgreSQL contention remains unverified.

Custom-role invitation acceptance inserts the account and assigns only the
already-authorized persisted target role inside the consumption transaction.
It does not bootstrap, assign or remove a temporary Customer membership, so
one new membership advances the membership revision once. The shared account
insertion preserves duplicate-email handling; the existing RBAC writer owns
assignment and continuity checks. Missing role or assignment failure rolls back
the account and receipt. Source regression unrun; admin provisioning is a
separate path, and PostgreSQL contention evidence remains pending.

Invite acceptance uses an unlocked ledger lookup only to locate the issuer,
then locks the issuer before the exact invitation and revalidates the digest,
account epoch and revocation under those fences. This avoids the inverse
issuer-delete/FK SET NULL lock order; committed consumption is rejected before
module/RBAC locks, with the unique receipt insert retained as final authority.
SQLite starts with the user write fence. PostgreSQL contention is unverified.

Administrative invitation choices are a read-only tenant projection for
`users:manage` (`inviteRoleChoices` in GraphQL). It excludes dynamic artifact
grants, requires current invite settings and an eligible issuer, and checks
both the request's and the persisted issuer's permission ceilings. Customer
is the implicit issuance path; it does not require the role-choice query.
New callers send `IssueUserInviteInput.roleTarget` with the displayed role UUID
and canonical slug. Issuance verifies the UUID while holding the exact
destination binding and re-authorizes the role under the transaction. The
legacy GraphQL `role` slug remains supported on its own; supplying both is
invalid. Deploy the owner before the updated editor.

The tenant invitation ledger returns a status on each row. It observes
issuance and same-tenant consumption in a single read. Alongside the
creation, expiry, and revocation dates it exposes `consumedAt` from the
matched receipt. No token digest, consuming account ID, or other receipt
details are returned. Revoked and Used
take precedence over expiration; an unused, unrevoked row expires at the
first server observation at or after its signed expiry. Refresh reads a new
snapshot. No additional credential admission or ledger writes are needed to
read status. An Issued row does not establish present-day eligibility to
accept. Deploy the status field on the server before upgrading the editors.

Both admin hosts query `userInviteLedger(limit, status, after, search, issuedFrom, issuedThrough)`
(or the equivalent Leptos server function). Search matches a bounded,
case-insensitive literal substring of invitee email; SQL wildcard characters
are treated literally. Optional `issuedFrom` and `issuedThrough` are inclusive
UTC calendar dates (`NaiveDate`, ISO `YYYY-MM-DD`, years 0001–9999). Either date
may be omitted; the same date in both fields selects that entire UTC day.
Invalid dates or reversed ranges are rejected. Only the issuance timestamp
is compared, not expiry or any terminal event. The owner applies all filters
together in SQL before cursor pagination and lookahead, including the full
last UTC day at database precision. This uses the existing ledger and its
tenant/issuance index; no migration is required. Deploy the server before
clients using the new arguments. Results are ordered by creation time and
UUID, newest first. The returned `nextAfter` is the last shown UUID only when an additional
row was observed. A continuation must resolve inside the same tenant even if
the anchor no longer matches the filter; a pruned anchor requires a refresh.
Each page reobserves current status; traversal is live, not a pinned archive.
GraphQL `userInvites(limit)` remains the unfiltered first-page projection
for existing clients.

Administrative invite revocation checks the request permission ceiling and
re-reads the active revoker and current module-filtered static `users:manage`
under actor -> invite -> module policy -> ordered actor-role fences. The
original issuer or target role need not exist. Current authority is required
even for idempotent retries. The shared ledger fence and transactional event
preserve acceptance/revocation exclusivity; source regressions are unrun.

Invite acceptance and administrative revocation serialize on the same
`auth_invites` issuance row. PostgreSQL/MySQL use a locking read; SQLite acquires
its write fence before rereading the row. A revocation committed first makes
acceptance fail as invalid, an acceptance committed first cannot be retroactively
revoked, and repeated revocation does not emit duplicate lifecycle events. The
unique `auth_invite_consumptions.token_hash` constraint remains the independent
single-use replay fence.
Issuance locks and reloads the active issuer, reads persisted grants and
hierarchy, and requires both the authenticated request ceiling and current
persisted authority to allow the same target role before signing. Acceptance
shares the delegation validator and computes hierarchy from the same
module-filtered grant view. The invitation feature flag gates both issuance
and acceptance, but not ledger access or revocation. This is deployment
configuration (`rustok.features.invites_enabled`), not a tenant override:
the generic `features` settings API reports the active deployment value and
rejects attempts to change it. When email verification is required, the
locked issuer must be verified at issuance and acceptance. Administrative
issuance and revocation re-read the exact ledger row after writing the
transactional event, before reporting success. The issuance ledger binds the issuer's
account recovery revision; acceptance rejects missing or changed revisions
even after status, mailbox or password ABA. Stop old binaries before applying
the Auth migration: it revokes unconsumed legacy invitations without backfill,
preserves accepted receipts and prior revocations, and requires new invitations.
Invites also bind the RBAC-owned membership revision under the same user
fence. Membership removal/reassignment ABA cannot revive an older invitation.
The binding migration revokes previously unbound pending invites, preserving
consumption history. The ledger also binds the exact IDs and static grant revisions of every issuer
membership role and the destination role. Those roles are locked before grant
reads; missing or changed bindings deny acceptance. An unbound ledger is
rejected before password preparation. Before commit, acceptance verifies that
the new account has exactly the locked destination UUID and slug. Missing
built-in destinations are initialized by RBAC at issuance without rewriting existing grants. Legacy
unbound invites are revoked at cutover. Invites also bind the static module policy digest, platform composition revision,
and tenant lifecycle cursor sequence under owner transaction locks. Issuance
and acceptance filter current grants using this uncached policy. The tenant-wide
sequence conservatively invalidates invites after unrelated tenant lifecycle
transitions, while composition changes affect all tenants. Artifact runtime
policy, out-of-contract writes bypassing owner cursors, and database rollback
remain outside this guarantee.

The host additionally composition-gates the OAuth protocol surface and discovery metadata with
`settings.rustok.features.oauth_enabled`; when the gate is closed the routes are not mounted and
OpenAPI omits them. This gate does not replace the per-request active-app, consent, scope, and
credential-epoch checks below.

RFC 7009 revocation is a host transport adapter over a transactional, family-scoped
service operation: the token hash is resolved inside the transaction, `family_id`
coalesces to the row id for pre-lineage rows, and the whole lineage is revoked with
one client/tenant/user-scoped update. Unknown hashes succeed without revealing
existence. Client authentication for revocation uses the security-only active-app
lookup, not presentation translation hydration. OAuth access JWTs are registered
credentials: the signed `jti` names a durable `oauth_tokens` access row, and the
host extractor fails closed unless that row is active and hash/client/tenant/grant/
subject-bound. RFC 7009 and security-family revocation revoke access and refresh
rows together, fencing already-issued access JWTs before their signed TTL.
Delegated rows also capture the consent epoch so revoke/re-grant cannot resurrect
older credentials.

The authorization and token endpoints parse a supplied OAuth `scope` using the
same RFC 6749 §3.3 grammar: nonempty, case-sensitive scope tokens separated by
single ASCII spaces. Malformed delimiters are rejected as `invalid_scope`;
only omission selects registered defaults or retains the original refresh scope.

Token exchanges verify the exact locked application's final stored state after
writing credentials. If a later write changes client policy or erases successful
usage bookkeeping, issuance and any predecessor consumption roll back together.
A usage statement that safely rolls back its own savepoint remains nonfatal.

OAuth application presentation copy is canonical in
`oauth_app_translations`, keyed by tenant, application and locale. The legacy
`oauth_apps.name` and `oauth_apps.description` columns are migration/backfill
compatibility fields, not runtime authority; the server's OAuth app owner wrapper
maps create, update and manifest-sync writes into translation rows and returns a
locale-scoped projection in the same transaction. Translation change-journal
writes verify the operation's stored revision and lifecycle against the final
presentation state before committing with the copy change. Manual copy edits and
Translation applies also confirm the requested locale, name and description rather
than returning the input or accepting any existing row as a receipt. A missing or
changed publication aborts the owner transaction. Readers must resolve copy through the
owner translation API, while credential validation must use security-only app
lookups and must not depend on presentation hydration. Transports must not add a
competing JSON or request-local fallback.

On PostgreSQL, the OAuth presentation journal assigns the visible `change_seq`
under a tenant-specific transaction lock in a deferred insert trigger. The
number reserved when an insert starts is provisional; the operation ID is
unchanged. This prevents a cursor from skipping a lower reservation that
commits after a higher one. Applying the ordering migration preserves existing
committed rows and their cursor positions. It does not repair events skipped
before deployment; a consumer with known stale state must reconcile from the
owner. The journal writer needs `UPDATE` as well as `INSERT` permission, and
its existing sequence must advance by one without caching multiple values or
cycling. SQLite uses its serialized writer and does not install this trigger.

## Purpose-separated host MACs

Auth derives distinct 32-byte keys with HKDF-SHA256 for OAuth browser confirmation
and password-reset credential binding. Host adapters use `auth_purpose_mac` rather
than raw shared-secret hashing or local HMAC. The canonical purpose labels
and proof encodings are unversioned: reset credential fingerprints are exactly
64 lowercase hex characters; OAuth consent proofs are a canonical positive
decimal expiry, dot and 64 lowercase hex characters. No prior-format decoder
or key derivation fallback is allowed. Outstanding forms and reset links must
be restarted after the coordinated pre-release host cutover. Persisted
session/refresh digests, JWT key derivation and durable authority MAC domains
are unchanged. See [canonical Auth MAC proofs](../../../../DECISIONS/2026-11-25-canonical-auth-mac-proofs.md).
Source regressions unrun.


## JWT keyring and rotation

Auth's private [keyring fixture](../tests/support/jwt_keyring.rs) composes the
four-purpose document from fresh RSA pairs provided by the public generic
test utility. The host includes the same test-only source for its adapter
fixtures. No Auth-purpose names, ring schema or configuration validation
belong in the public test utility. The production document builder remains
the authority; no fixture code is compiled into production.


Auth uses four independent rings: access (direct and OAuth), password reset,
email verification, and invite. Each has one active key and bounded verification
history. Special JWTs require a purpose-specific `typ` and `kid`; access retains
the existing `JWT` type. The caller selects the ring before inspecting the header. Host startup eagerly
prepares all four rings as one immutable snapshot; clones share both the raw
key inputs and the prepared result. Direct
constructors prepare on first use. Key configuration changes detach the candidate
before mutation; invalid candidates never replace the prior snapshot. Only Auth-emitted JOSE
fields are accepted; unknown fields, duplicate IDs and missing or null IDs
fail closed for every JWT purpose.

Unknown fields in `settings.auth` fail configuration deserialization rather than
silently falling back to JWT defaults. Correct misspelled or obsolete override
names before startup.

The executable server accepts exactly one JWT key source: the complete
generation-bearing document named by `RUSTOK_JWT_KEYRING_FILE`. This variable
is mandatory in development and production. Missing files, incomplete purpose
rings, non-RS256 rings, invalid RSA material, mismatched key pairs and invalid
history fail closed. The executable has no HS256/default-key fallback and does
not accept startup RSA, inline PEM or keyring environment overrides.

`settings.auth` is policy-only: `refresh_expiration`, `issuer`,
`audience` and `min_password_length`. Algorithm selectors and key-source
fields are rejected when the file source is selected; they are not silently
ignored. The host MAC root remains separate from JWT signing and verification
material.

The current unversioned document schema requires four entries: `access`,
`password_reset`, `email_verification` and `invite`. Each entry requires
a `keyring`, `rsa_private_key_pem` and `rsa_public_key_pem`; no algorithm
field is accepted. The four RSA moduli must be distinct. Each keyring accepts:

- `active_kid`: 1–64 ASCII letters, digits, hyphens or underscores.
- `verification_keys`: up to 16 objects with `kid`, public RSA PEM
  `material`, and exclusive Unix-second `verify_until`.
- No symmetric key material, algorithm override or fallback field is accepted.
  The independent MAC root is never used or HKDF-derived as JWT key material.

RSA keys must parse as actual public/private RSA material with a modulus of at
least 2048 bits. The signing boundary checks that the private key matches the
configured public key; purpose isolation uses canonical RSA moduli, not PEM
formatting. All four pairs are prepared as one immutable candidate before
admission. The MAC root is separately validated for minimum length and PEM
exclusion; those checks do not prove its entropy or independence.

### Cutover and rotation

All access and special JWTs require an explicit valid key ID. The raw host
MAC root cannot enter any JWT ring, including history. There is no migration
bridge for missing-ID or shared-root tokens. Reissue development tokens and
special links through canonical issuance. The format cutover requires all
hosts and operators to stop and follows the retained-state rules below.
See [mandatory JWT key identity](../../../../DECISIONS/2026-11-25-jwt-mandatory-key-identity.md).

Access JWTs explicitly carry `grant_type` and `scopes`, including direct
session tokens with an empty scope list. Missing or null fields are rejected;
no principal is inferred from absent claims. Direct sessions have no OAuth
client or durable OAuth access-token ID; OAuth access requires both. Every
new direct access JWT also carries a random non-nil `direct_nonce`, including
refresh and proof-bound recovery: identical `iat`/`exp` values cannot repeat a
bearer. Direct tokens omit `jti`; OAuth tokens omit `direct_nonce`. Missing,
null or nil direct nonces and supplied OAuth nonces are rejected. The nonce is
not persisted and does not replace session or OAuth revocation authority.
Direct access JWTs predating the nonce require refresh or reissuance; their
refresh credentials and sessions remain valid. Drain old issuers before
admitting updated readers: an old replica could otherwise sign nonce-less
access tokens that updated replicas reject. OAuth tokens are unchanged.
Every invite has a mandatory non-nil unique `jti`; missing, null and nil
nonces are rejected. The exact token digest remains the single-use authority.
A baseline-role invite may omit its optional custom-role slug.
Reissue noncanonical development credentials. See the
[canonical JWT claims ADR](../../../../DECISIONS/2026-11-25-jwt-canonical-claims.md).

For RS256 rotations, distribute the next public verification material to
all replicas first, then promote its matching private signer and retain the
outgoing public key until its JWTs expire. Verification history is public-only;
never reuse key IDs or RSA moduli across purposes or identities. The exclusive
cutoff is checked both during selection and after signature verification.
The mandatory generation-bearing file is the only executable host source and
supports atomic process-local hot reload. Auth request paths reuse prepared
encoding/decoding keys and indexed verification history; the JWT library still
constructs its internal crypto providers per operation. Unmanaged process-local
publishers share the durable ledger's terminal key-identity and non-increasing
retirement rules for their entire process lifetime. They do not preserve
history across restart or coordinate replicas; executable hosts still require
durable admission.

Focused regressions cover staging, promotion, retirement and exact key
selection with two independent RS256 key pairs, plus OAuth access and missing-ID
rejection. Compile and multi-replica execution evidence remain pending.
See [purpose keyring ADR](../../../../DECISIONS/2026-11-25-jwt-purpose-keyrings.md).

### Access JWT signing algorithms

The [per-key access JWT decision](../../../../DECISIONS/2026-12-08-access-jwt-key-algorithms.md) enables RS256 and ES256 for direct and OAuth access JWTs.
Password reset, email verification and invite remain RS256-only. The mandatory
complete generation document selects the signer; there is no startup fallback or
tenant-level algorithm setting. Every startup candidate passes durable generation
admission before publication.

The independent MAC root is not JWT material. It continues to serve host MAC
proofs, OAuth consent CSRF, credential binding and durable authority/witness
domains. HMAC-SHA256, HKDF-SHA256 and Argon2id remain in their non-JWT roles.
The root must be independently provisioned symmetric secret material; PEM
public/private keys and certificates are rejected at JWT preparation, host
MAC proof derivation and durable fence MAC derivation. Production additionally
requires at least 64 non-whitespace bytes and rejects known placeholders and
low-diversity values. These representation checks do not prove entropy or
independence of arbitrarily encoded material. Auth validates this policy
without exposing the root through the public AuthConfig API.

The Auth-owned database-free `validate-jwt-keyring` command uses the same
document parser and policy checks as the host. Full development Compose runs
it in the migration container before applying application migrations. The
browser-smoke and reference-artifact CI host jobs provision fresh isolated
RSA keyrings in runner temporary storage and remove them after use; private
keys are not placed in the repository, logs, artifacts or caches.

Authenticated metadata binds the exact key ID, purpose, algorithm and verifier.
The access ring records its active signer's algorithm; its bounded public-only
history can contain RS256 and ES256 together. All other rings, including history,
are RS256-only. Unsupported algorithms, including HS256, fail closed. No existing
database or authority state is converted by this change. Never reset an enrolled
authority or witness to bypass admission.

### Isolated development and test provisioning

On POSIX systems with Python 3.9+ and OpenSSL, explicitly create a new
generation-1 file for a **fresh, isolated** development/test security store:

```sh
install -d -m 0700 "$HOME/.local/share/rustok-dev"
python3 scripts/dev/provision-jwt-keyring.py --output "$HOME/.local/share/rustok-dev/jwt.json"
export RUSTOK_JWT_KEYRING_FILE="$HOME/.local/share/rustok-dev/jwt.json"
```

The full development Compose stack mounts the same dedicated directory
read-only into both the migration and server containers. Before any application
migration, the migration container runs `rustok-server validate-jwt-keyring`;
this invokes the Auth-owned parser and cryptographic validation rather than a
shell/Python duplicate. The dev startup script checks ownership and file
permissions before Compose starts and does not generate keys or reset security
state. Direct executable launches also require
`RUSTOK_JWT_KEYRING_FILE`; there is no static fallback.

The provisioning helper creates four independent RSA key pairs with distinct
key IDs and writes a complete file with mode `0600` outside the checkout. It
refuses replacement even if concurrent provisioning targets the same path.
File data and the published directory entry are synchronized before reporting
success; an uncertain directory sync must not trigger key regeneration. The
launcher rejects mounting HOME or a repository ancestor. It never generates or
modifies the independent MAC root. Supply that root separately. The file uses
the currently admitted document shape; no startup generation, production
fallback, or authority/witness reset is introduced.

Do not use this command as a rotation, recovery or conversion procedure for
an enrolled store. Use a different private output path for each isolated
test store. To explicitly select ES256 in a fresh store, add
`--access-algorithm ES256` to the provisioning command. Without that flag the
provisioner stays on RS256. The three link keys remain RSA in both cases.

### Process-local hot reload

`RUSTOK_JWT_KEYRING_FILE` is mandatory and must identify a trusted
secret-manager-mounted JSON file. No startup algorithm, inline RSA PEM, keyring or environment-backed key
source is accepted; those fields are unknown and fail closed. Auth validates
the complete document as one candidate. `AuthSettingsOverrides` contains
policy fields only and is applied separately from key preparation. There is
no startup key environment resolver or alternate key source.
The file is limited to 256 KiB and requires a generation from 1 through 2^63-1 and a complete
set of four purpose entries. The document has one unversioned format;
obsolete schema tags and unknown fields are rejected. Generation is a
monotonic security-state identifier, not a format version.
See the [canonical keyring document ADR](../../../../DECISIONS/2026-11-25-jwt-canonical-keyring-document.md).
Example shape (replace every placeholder with a distinct, matching RSA key pair):

```json
{
  "generation": 1,
  "access": {
    "keyring": { "active_kid": "access-1" },
    "rsa_private_key_pem": "<access-private-pem>",
    "rsa_public_key_pem": "<access-public-pem>"
  },
  "password_reset": {
    "keyring": { "active_kid": "reset-1" },
    "rsa_private_key_pem": "<reset-private-pem>",
    "rsa_public_key_pem": "<reset-public-pem>"
  },
  "email_verification": {
    "keyring": { "active_kid": "verify-1" },
    "rsa_private_key_pem": "<verification-private-pem>",
    "rsa_public_key_pem": "<verification-public-pem>"
  },
  "invite": {
    "keyring": { "active_kid": "invite-1" },
    "rsa_private_key_pem": "<invite-private-pem>",
    "rsa_public_key_pem": "<invite-public-pem>"
  }
}
```

An explicit access entry instead uses `algorithm`, `private_key_pem` and
`public_key_pem` alongside `keyring`. For ES256 use a P-256 PKCS#8 private
key and its matching PEM public key with an uncompressed point. The RSA
entry above remains valid. Entries in `keyring.verification_keys` use `kid`,
`material`, `verify_until` (exclusive Unix timestamp in seconds) and an
optional `algorithm` defaulting to RS256. Set `"algorithm": "ES256"` on
each ES256 history entry.

To switch signers without a cluster drain, first publish a generation that
adds the candidate only as a public verifier and admit it on all replicas.
Then publish a higher generation with the candidate active and the outgoing
key in public history. Allow the full access-token lifetime past the last
possible issuance by the outgoing signer when choosing its cutoff. A retired
signer cannot become active again; provision a new key to switch back.
Only use this procedure when all participating hosts support both algorithms.

Replace the mounted file atomically and increase `generation`. The host checks every two
seconds, validates all four rings and production secret policy before publication,
then replaces the generation and prepared keys together under a write fence.
Existing AuthConfig clones share the live source. Synchronous signing and
verification hold a read fence; no fence is held through database or network IO.
Failed reads, invalid documents, stale generations and incompatible successor
keys retain the last-known-good snapshot. A rejected file revision is retried
when its contents change. Never reuse an ID or key material: durable admission enforces identity
continuity, purpose separation and terminal removal. The root MAC secret and issuer/audience/TTL/password policy are not
rotated here.

### Operator access signing status

The host-only GraphQL query `accessJwtSigningStatus` reports the answering
replica's generation and its leased signer (`kid`, `algorithm`) plus unexpired
verification-only keys (`kid`, `algorithm`, `verifyUntil`). The generation
and exclusive Unix-second cutoffs are decimal strings, so large values are
lossless. A missing runtime reports null; an enrolled replica with no usable
lease reports its generation with a null signer. Only explicit host read
authority is accepted, not a tenant's settings permissions.

No key material, fingerprint, configuration path or write capability is
returned. This is a replica observation, not proof of cluster convergence or
a receipt for switching. Verification-only entries are not signing candidates.
The deployment source remains the only writer of complete key generations.

Both admin clients expose the source observations in **App Connections**.
A host operator can choose a verification key and ask for an isolated
preflight. A matching positive reply provides only the generation and key
arguments for the local deployment command; no file is selected or written
by the browser. Refresh shows the serving state again, without assuming
the command ran.

### Activating a prepared access key on one development host

For an **isolated POSIX development host**, use
`scripts/dev/activate-jwt-access-key.py`. The current generation must already
contain the next key as an unused verification-only entry. Prepare a separate
document for exactly the next generation: put the selected key pair in
`access`, move the outgoing public verifier into history, and leave the other
history and all three link rings unchanged. This command requires an outgoing
cutoff more than 30 days and two minutes away (the maximum configurable access
lifetime plus handoff allowance), and a staged key with over two minutes left.

Run from the deployment side of the private directory mount. Both documents
and a host-read token file must be caller-owned private regular files outside
the checkout. Pass the built server binary and its matching configuration
environment for the existing database-free validator. The port must address
the exact same development server directly on IPv4 loopback, not a proxy or
load balancer. All writers of this directory must cooperate with the command's
file lock; do not use a single-file bind mount or a secret-manager-controlled
path.

```sh
python3 scripts/dev/activate-jwt-access-key.py activate \
  --active /private/jwt.json --candidate /private/jwt-next.json \
  --server-bin /path/to/rustok-server --expected-generation 2 --kid access-ec \
  --host-token-file /private/host-read-token --port 5150 --confirm
```

The CLI polls the development-only, read-only `POST /health/jwt-signing`
operation on the listening replica. It requires a loopback peer and the
explicit host-read credential. It does not resolve a tenant or accept a tenant
session as operator authority. The preflight checks that the exact generation
contains the unused staged verifier and the answering replica holds the only
tracked current grant. This is the same Auth decision the admin GraphQL preview
shows, not a reservation. The command validates both files, checks the current
signer and staged identity metadata, then atomically replaces the document.
Runtime admission still owns actual activation.

Exit zero and `locally_active` mean that the answering server reported the
exact generation, key ID and algorithm under a live lease. Exit two means
file durability or application could not be confirmed; do not rewrite or
roll back the file in response. Recheck without writing:

```sh
python3 scripts/dev/activate-jwt-access-key.py observe \
  --generation 3 --kid access-ec --algorithm ES256 \
  --host-token-file /private/host-read-token --port 5150
```

This does not activate a production cluster, expose private material to the
browser, or create a tenant mutator.

### Optional activation button on the isolated development host

The CLI remains the publication boundary. With no opt-in, both admin clients
keep the read-only review and show the CLI arguments. To enable the button on
a non-production Unix development host, set `RUSTOK_DEV_JWT_ACTIVATION_DIR`
to a trusted, absolute deployment directory containing:

- a trusted copy of the repository's `activate-jwt-access-key.py`, or a link to it;
- `jwt-next.json`, the prepared, separate next-generation document;
- `host-read-token`, a private file registering a distinct read-only operator
  credential on the same host for the CLI's direct loopback observation.

The same server must be reachable on its configured port at IPv4 loopback.
The activation inputs must still be outside a RusTok checkout; this is checked
from their actual directories, not the location of the copied script.
It must have Python 3.9+ and owner write access to the private active
keyring's directory. The regular read-only container mount is intentionally
not a writable deployment. The runtime binding and its environment must
match the same server binary used for validation. Do not mount an executable
script or directory controlled by an admin UI user. Production mode refuses
this opt-in, including a release build enforcing the production security policy.

Only host-manage authority can submit the same-origin operation. UIs send the
expected generation and key ID, never paths, credentials, algorithms or file
contents. The host checks the same single-replica preflight and invokes the
existing CLI without a shell. Only a successful child exit followed by the
exact leased signer observation receives a local success result. A cancelled
or unconfirmed operation has no safe automatic retry; reload the observed
generation before another explicit attempt. No production cluster activation
is provided.

### Durable generation admission

The Auth-owned fence migration inventory is shared by application schema
installation, the independent authority import and Auth regression fixtures.
The durable fence, authority, witness and observability regressions use stable
canonical identities across generations. Per-key metadata identifies the allowed
signature algorithm and does not act as a request-side selector. Source regressions
cover mixed verifier staging/promotion, terminal retirement and rejection of
unsupported or inconsistent algorithm metadata; test execution remains pending.
The three pending migration identities remain append-only until the
[consolidation admission guide](../../../../docs/guides/safe-database-migrations-and-squashing.md)
is satisfied. Do not infer permission to reset a retained security database
from the pre-release label. The implementation plan records the candidate
range and remaining verification gates.

Apply the Auth-owned migration before starting the host. Generation zero is
reserved exclusively for the empty/uninitialized ledger; no runtime can use
it or acquire a JWT lease at that generation. Every server startup requires
a complete file candidate and durable admission. The database singleton
authenticates canonical key metadata
and lifetime key ID/material bindings with keys derived from the stable host
MAC root. It does not store signing keys, raw HMAC secrets or PEMs. A candidate
must be admitted durably before a local publication, including startup. An
identical canonical generation can restart; older or conflicting generations
cannot. Removing a key ID or material is terminal, even if a later document
renames the material or places it in another purpose. RSA modulus reuse and
exact modulus/exponent continuity are checked separately. An active key moved to
history cannot sign again; newly staged verification keys can be promoted once
before expiry. Initial history is conservatively verification-only; enroll
before staging a future signer. Retained deadlines can only shorten.
The 8192-identity ledger limit
fails closed rather than forgetting retired identities.

There is no static-mode HTTP runtime: every host uses an admitted positive
generation. Keep the MAC root and database authority stable; do not restore
an older database or run an older host binary. Stop old writers before
enrollment. An unavailable database or unknown publication result terminates
the host during admission; a crash after durable commit but before local
publication can recover by restarting with the committed generation. A
rejected candidate retains the local snapshot.

### Cluster JWT lease and drain barrier

All HTTP hosts require a current database lease for JWT signing and
verification; there is no static mode. Renewal confirms the exact durable
generation and canonical metadata. Auth checks a ten-second local monotonic and wall-clock
deadline before and after crypto; the DB records a conservative fifteen-second
maximum lease horizon. Candidate activation checks the fixed source, immutable local policy,
cluster-managed publisher and monotonic generation before reserving a durable
replica grant; publication rechecks compatibility under its write fence.
The host supervisor runs every two seconds from
bootstrap through serving. For an incompatible generation change the database
closes old renewal for up to 60 seconds and returns Draining until all old
lease horizons have elapsed. The same candidate is retried without requiring
a file edit. Compatible generations can use the rolling path below. A disconnected or
stale host cannot extend its local JWT authority; it can converge after
receiving the committed document. An abandoned drain expires and permits
the still-current generation to resume renewing.

The fallback drain may briefly interrupt JWT operations. It assumes a
single authoritative database primary and independently disciplined host clocks.
Clock guards now detect bounded discontinuities and close the local gate;
see the clock protection contract below. Stop all
older/unmanaged host binaries and apply the Auth migrations before cutover.
A database error terminates the host. A missing or denied lease fences JWT
operations; the mandatory file-backed host keeps polling for an admitted
successor while its previous lease is fenced after expiry. The host's critical `jwt_cluster_lease` readiness check samples the
same local gate after awaited dependency probes, returning 503 when the lease
is unavailable. Supervisor shutdown permanently closes the publisher's local
crypto gate; delayed renewals and candidate publication cannot reopen it.
In-flight business transactions already authorized are not cancelled.
Root rotation and rollback of the independent authority itself remain separate work. Keys removed before first enrollment are
not known to the ledger.

### Rolling replica admission

Every process registers its UUID incarnation and exact prepared verifier
metadata with each lease. After installing a new generation under the
local write fence, the same incarnation ACKs replacement and removes its
older grants. Disconnected or unacknowledged grants remain until their
database-clock deadlines. Reserving a candidate lease is not an ACK.
Add a new verification-only key to a generation retaining the current
signer; distribute it before promoting the new signer in the next document.
Retain the previous signer as verification history for the full remaining
JWT lifetime. Both generations must verify each other's signer for the
entire overlap plus a safety margin, and existing live verification
deadlines must be preserved. A compatible promotion
waits for all outstanding older incompatible grants to be acknowledged
or expire without closing renewal for the current generation (AwaitingReplicas). A new
local lease and the new keys are installed atomically. An incompatible
change or removal of still-valid history uses the existing drain path.
Unchanged waiting files retry automatically.

The registry is bounded to 256 outstanding process/generation grants and
4 MiB. Old anonymous leases from migration must expire before rolling
admission. Delayed file distribution or capacity pressure may fence
individual replicas; this is not a universal zero-downtime guarantee.
Use the trusted primary, disciplined clocks and compatible upgraded hosts.
### Emergency distributed revocation

From the trusted operator environment connected to the same authoritative
database, inject the stable host MAC root via the secret manager as
`RUSTOK_JWT_REVOCATION_ROOT` and execute:

```sh
rustok-cli auth jwt-revoke --purpose access --kid access-1 --confirm
```

Supported purposes are access, password-reset, email-verification and invite.
The target must have been enrolled in the lifetime ledger. Revocation is
permanent, idempotent, and does not require a replacement file. The receipt
reports the first recorded database-clock revocation time and the conservative
outstanding lease horizon (milliseconds since Unix epoch), not an immediate
cluster-wide completion guarantee. The emergency write compares the ledger
tag rather than competing with lease-only updates and returns the horizon
from the updated row. Duplicate CLI options are rejected. Do not pass the
root on the command line.

The authenticated ledger denies new grants and admission containing revoked
material. A replica observing revocation fences its whole local JWT runtime
and readiness, including if its file is unchanged; disconnected replicas
expire their local lease. Existing grants can remain usable for up to ten
seconds from their local grant start under the documented clock assumptions.
Recovery requires a higher complete generation without the revoked key
and a conservative drain of incompatible outstanding grants. Retain only
uncompromised material. Already-authorized business IO is not cancelled.
Generation zero is reserved for the empty ledger and cannot represent an
enrolled runtime or JWT authority. Stop older binaries before use; unmanaged embedders, root
compromise and rollback of the independent authority are outside the contract.

Source regressions are authored, unrun.

See [emergency revocation ADR](../../../../DECISIONS/2026-11-25-jwt-emergency-revocation.md),
[durable generation fence ADR](../../../../DECISIONS/2026-11-25-jwt-generation-fence.md),
[cluster lease barrier ADR](../../../../DECISIONS/2026-11-25-jwt-cluster-lease.md)
and [rolling replica admission ADR](../../../../DECISIONS/2026-11-25-jwt-rolling-admission.md).

### Clock discontinuity protection

Managed leases expire when either the ten-second monotonic or wall-clock
deadline elapses. Both clocks are checked before and after crypto. Local
and authority clocks are anchored for their lifetime; divergence over one
second latches a fault. Authority reads must finish within one second and
the sampled database timestamp must be within the host read interval plus
or minus 500 ms. Slow samples are refused; detected clock faults are sticky.
A diagnostic scrape can close the same gate, never renew it. A new generation
cannot clear a fault. Fix independent UTC synchronization and restart only
after the conservative lease window has elapsed on a reliable external clock.
Emergency revocation remains possible during an incident because it never
grants or expires authority; its wall-clock receipt is not elapsed-time proof.

This does not detect coherent failure of all clocks or a freshly started
host with a false time source. Independently synchronize hosts to UTC within
500 ms, keep the primary trusted and stop older binaries. Independent-authority rollback protection remains open. No migration is needed. See the
[clock discontinuity ADR](../../../../DECISIONS/2026-11-25-jwt-clock-discontinuity.md) for assumptions, recovery and
verification. Source regressions are unrun.

A lease that has been observed expired cannot reopen on a backward wall-clock
step. A fresh durable grant is required. Generation zero is not a runtime
generation and cannot obtain a JWT lease.

### Independent JWT authority

Production requires an independently administered PostgreSQL database outside
the application backup/restore domain. Set `RUSTOK_JWT_AUTHORITY_DATABASE_URL`
and a stable, non-nil `RUSTOK_JWT_AUTHORITY_ID` UUID through trusted deployment
configuration. Partial configuration is refused. The UUID is authenticated
with the stable host MAC root and verified with the ledger on every authority
read and CAS write; callers must match the pinned root even at generation zero.
No host creates or reseeds the independent store automatically.
Development hosts may use the application DB only if both settings are absent;
that mode has no rollback protection. Revocation CLI always requires the
independent settings.

Cut over offline: apply existing source migrations, stop all older hosts
and CLI writers, wait for every lease and drain to expire, and back up the
trusted source. Create a new empty PostgreSQL database in a separate restore
domain; set the authority settings and `RUSTOK_JWT_REVOCATION_ROOT`, point
the CLI runtime at the trusted source, then run:

```sh
rustok-cli auth jwt-authority-init --confirm
```

Import preserves the authenticated ledger and all grant/horizon fields in
one destination transaction. Existing schemas and active source leases/drains
are refused. Never initialize from an old application snapshot during recovery.
The source remains historical evidence, not a runtime fallback. All hosts
and emergency commands must use the same pinned authority. Provision restricted
runtime credentials, verified TLS and independent backup/failover.

Restoring application data does not roll back JWT generation, key tombstones
or revocations. It does not protect restored sessions, refresh tokens, OAuth
or RBAC, or protect against loss/rollback of the independent witness itself.
Generation zero represents only the empty ledger and cannot be used as a
runtime. Do not resume traffic after loss of current authority. See the [independent authority ADR](../../../../DECISIONS/2026-11-25-jwt-independent-authority.md).
No new application migration. Compilation and PostgreSQL restore/cutover
evidence remain pending.

### JWT rollback witness

The independent authority now also requires `RUSTOK_JWT_WITNESS_DATABASE_URL`
in a third restore domain. Both external PostgreSQL URIs require an explicit
TCP host/database and `sslmode=verify-full`; only `sslrootcert`, `sslcert`
and `sslkey` may be supplied additionally. Partial configuration is rejected.
The witness stores an HMAC-authenticated exact metadata checkpoint including
a monotonically increasing revision and every grant/horizon. All reads and
all five mutation paths verify it. Mutations lock authority then witness,
commit witness first and return success only after both durable commits.
Mismatch or uncertain write commit fences local JWT, including cancellation
of the asynchronous writer after entering the commit phase. The shared fault
latch remains closed until restart after offline recovery.

For an existing independent authority, stop all older hosts and writers,
wait for all leases and drains to expire, provision an empty separate witness
database and run (with the stable root in `RUSTOK_JWT_REVOCATION_ROOT`):

```sh
rustok-cli auth jwt-witness-init --confirm
```

Fresh deployments must first run the independent authority import above.
Do not reimport an existing authority. After a rollback or interrupted commit,
stop all writers, wait for leases and independently verify the current witness;
then run `rustok-cli auth jwt-witness-recover --confirm`. This copies only the
authenticated checkpoint, preserves grants and refuses to lower the authority
revision. Never reset/reseed the witness or restore it from an older backup.
Restart fresh processes only after successful recovery. A joint rollback of the
authority and witness cannot be detected by this model. See the
[witness ADR](../../../../DECISIONS/2026-11-25-jwt-rollback-witness.md) for durability, failure-domain and runtime
verification requirements.

### Operational observability

The existing host-authorized metrics endpoint exports `rustok_auth_jwt_*`.
`independent_authority` reports whether an external pinned authority is configured.
`witness_configured` and `witness_fenced` report witness configuration and sticky
fault status; `JwtWitnessFenced` is a critical alert.
The Auth owner reads the same authority row and authenticates its ledger;
the read never renews a lease or modifies the database. The host bounds the
diagnostic query to two seconds. Failure exports `collection_status=0`
and NaN for unknown cluster gauges; local metrics remain available.
No key IDs, fingerprints, paths, replica UUIDs, tenant IDs or secrets are exported.

- `local_generation`, `local_ready`, `local_emergency_fenced`,
  `local_state_available` and `local_lease_remaining_seconds` sample the
  actual local crypto gate after DB IO. `local_clock_fenced` and
  `authority_clock_fenced` expose sticky detected clock faults.
- `durable_generation` and signed `generation_lag` compare independent
  database and local samples. Every HTTP host reports an admitted positive
  generation; generation zero represents only the empty ledger.
- `current_grants`, `stale_grants`, `current_grant_replicas` and
  `stale_grant_replicas` count unexpired conservative grants and distinct
  incarnations within each class. An incarnation may be in both classes.
  A grant is not proof of local installation or an online replica.
- `revoked_bindings` counts durable lifetime revocations (a gauge).
  `current_revoked` and `revoked_grants` identify current and outstanding
  material affected by revocation, including independent CLI operations.
- `drain_remaining_seconds`, `untracked_remaining_seconds` and
  `lease_horizon_remaining_seconds` use database time.
- `operations_total{operation,outcome}` has bounded labels for renewal,
  activation, grant denial, admission, ACK and reload. Counters are local,
  reset on restart, and can overlap (e.g. renewal denial and its reason).
- `ack_attempt_duration_seconds_sum/count` measures the immediate
  post-installation ACK attempt, including deferred/error results, not
  cluster-wide convergence. Later renewal cleanup is reflected in the
  outstanding grant gauges.
- `pending_generation` and `pending_seconds` track continuous local waiting
  for the same generation across drain, replica and grant retries. Clear on
  source loss, rejection, unchanged processed file or publication. This
  excludes pre-listener startup waiting.

Scrape each target with the deployment's existing host-read authority.
Use max, not sum, for the replicated database gauges; local gauges and
counters are per target. Sustained negative lag may indicate regression,
but transient negative values may be a sampling race. Monitor missing
targets and scrape failure via up and deployment inventory. Initial
Prometheus rules cover unavailable collection, closed gate, generation
lag, revoked current material and waiting rotation. They are operational
signals, not authorization. No new migration or public API is required.
Compilation, regressions, promtool and independent-replica runtime scrape
evidence remain pending.

## JWT principal and invite admission

Access JWT encoders and decoders enforce the canonical `AuthPrincipalKind`
classification. Direct JWTs require a non-nil session and issuance nonce, and
no OAuth scopes or registration ID. Delegated and service JWTs require non-nil client and durable
registration IDs, a nil session and an admitted OAuth access grant. The
`refresh_token` exchange still issues an `authorization_code` access grant.
Signature admission does not replace the host's live session or OAuth row
checks. User-admin provisioning of an artifact-bearing role additionally
requires direct-session module administration in both request and live
ceilings. The same rule protects all current memberships of an existing
artifact-bearing user during administrative update/deactivation, including
password, email and status changes; self-service is unchanged.
Invite issuance and acceptance deny such roles because the ledger
binds only static role grants; a grant attached after issuance cannot be
inherited through the invitation. Invite issuance and verification share the same custom-role predicate:
custom roles require the Customer baseline and a nonblank slug of at most 64
bytes. New invitation JWTs carry a random non-nil `jti` so independent issuances
with identical claims and timestamps cannot collide in the unique token-digest
ledger. Legacy invitations without a `jti` are rejected and must be reissued
through the canonical issuer. Source regressions are not yet executed.

## JWT and browser confirmation hardening

The independent MAC root requires at least 32 non-whitespace bytes (64 in
production) because browser confirmation and credential binding use it. The
root is not JWT signing or verification material. JWT validation enforces `iat > 0`, `iat <= now`, `iat < exp`,
and `nbf` when present; checked duration construction rejects out-of-range TTL.
OAuth browser confirmation MAC v4 includes the direct session ID and rejects
expiries beyond its ten-minute window. Source regressions unrun.

## OAuth revocation client fence

RFC 7009 revocation rechecks the authenticated client snapshot under the app
mutation lock before inspecting the token. A change to the client identity,
type, or secret invalidates the preflight authentication; unknown tokens still succeed
for an authenticated client. Authorization-code and refresh-token replay
revocation revalidate the active client snapshot and grant under the same
app mutation lock, rejecting stale authentication before changing a family.
Token exchange and revocation use the same client authentication policy.
A public client authorization covers only user-delegated credentials. On the
hybrid first-party application, the browser can still revoke its delegated
tokens without a secret, but the SSR backend must authenticate with its current
client secret to revoke service tokens. An explicitly supplied first-party
revocation secret is verified, not ignored. Revocation outside the authenticated
scope is indistinguishable from an unknown token. Embedded applications have no
OAuth client authentication mode.
Source regressions unrun.

## OAuth issuance fences

Application configuration and JWT scope arrays contain individual
[RFC 6749 scope tokens](https://www.rfc-editor.org/rfc/rfc6749.html#section-3.3),
not scope parameter strings. Whitespace-packed, quoted, escaped or non-ASCII
elements neither match authorization scopes nor pass OAuth JWT signing or
admission. Opaque, valid scope names and namespace wildcards keep their
case-sensitive meaning. Existing invalid application configuration must be
corrected before those values can be used as default scopes.

Runtime grant admission checks both the registered grant array and the client
application type through the same model predicate used by authorization-code
issuance, token exchange and access-token admission. Embedded and unsupported
application types cannot issue or use OAuth credentials even if their persisted
grant array is inconsistent. Service clients admit only client credentials;
mobile and third-party clients admit only delegated grants; first-party clients
may admit both. Refresh additionally requires explicit authorization-code and
refresh grants. Security-only RFC 7009 revocation remains available independently
of issuance eligibility. Source regression definitions are unrun.

Browser approval and authorization-code issuance share one transaction. The host
locks app, user and direct session in order, rechecks ownership, session liveness,
email policy and access credential expiry, then grants missing consent only for
explicit approval. The same locked session and access deadlines are rechecked
before code insertion and before commit; expiry or code insertion failure rolls
back the consent change. Code issuance builds the expected exact row independently
of INSERT RETURNING and re-observes the scoped code, locked app/user/session
and captured active consent after insertion. A mismatch aborts the transaction
including consent approval; final expiry is measured from the expected code
at database precision. No additional write locks or deferred-trigger guarantee
is introduced. Consent grant and revocation share one retirement primitive:
snapshot all previously unrevoked token/consent and unused code rows in the
exact app/user/tenant intersection before writes, require the expected affected
counts and complete terminal rows, and reject any surviving outstanding
credential. A grant must retain exactly the intended new consent (identity,
scopes, timestamp and unrevoked state); a revoke must leave none. Browser
approval retains the receipt through code insertion and permits only its
independently verified new pending code. Standalone grants also re-observe
the locked app and user. Repeated revocation leaves old terminal evidence
unchanged. Reads are batched; snapshot memory is proportional to outstanding
credentials. Already-terminal or unrelated rows and deferred commit effects
are not certified. SQLite fault regressions are authored, unrun.
Code exchange admits only the interval
`created_at <= now < expires_at`, using one timestamp for the conditional
consumption and its recorded use time. Prepared access/refresh deadlines are
rechecked after insertion before commit. Service-token responses likewise
compute remaining durable access lifetime after commit instead of advertising
the original TTL. The Auth signer returns the precise issuance sample and
exact signed whole-second expiry; both service and delegated access rows store
that expiry, with the original refresh-family deadline applied before signing.
New exchanges record monotone app usage inside the credential transaction,
not in an awaited post-commit write. The app owner isolates ordinary usage
statement failures in a savepoint; a confirmed rollback preserves issuance,
but an uncertain savepoint result or changed app snapshot aborts settlement.
Recovery does not record another exchange. Responses derive remaining whole
seconds after commit, and prepared credentials dated after the current clock
fail closed. Usage rollback/monotonicity regression sources are unrun. Existing access rows
retain their stored expiry; validation still takes the earlier signed/durable
deadline. The live Auth runtime serializes credential wall-clock observations and
latches any observed backward step, even inside the JWT lease's divergence
tolerance. Managed signing and verification themselves sample the same
high-water mark before and after crypto, including failed verification.
All four JWT decoders use the checked post-verification UTC observation for
the exclusive claim expiry and historical verifier retirement checks, rather
than an independent unchecked wall-clock reading. Source regressions are unrun. OAuth token admission, refresh replay classification, locked rotation,
recovery and pre-commit/response checks use that clock; access extraction samples
before signature validation and after asynchronous policy reads. The gate also
rechecks the managed lease and emergency/shutdown fences. Fixed embedders retain
their existing behavior. Explicit revocation is not disabled by this gate.
OAuth code issuance, standalone consent grants and token issuance/rotation/recovery
also reserve the active tenant before app and subject locks, retaining that fence
through commit. Both standalone consent entrypoints use the same strict grant
path. Protective replay revocation can still invalidate an inactive tenant's
credentials. Browser confirmation binds the original account recovery revision
as well as the direct session. Account credential changes require a fresh
confirmation even when the same session is preserved, and code issuance checks
the admitted revision under the user lock. Open confirmation forms issued
before this binding was added must be reopened. Issuance and verification use
the same clock; the verified MAC expiry remains an exclusive deadline through locked
session/consent checks and code persistence. New consent uses the sampled
admission time. The code's own expiry is checked before commit and after its
acknowledgement; no code is published if the gate closes after commit (the
committed grant cannot be rolled back at that point). Non-browser bearer
authorization also uses this gate without gaining consent-grant authority.
Self-service profile updates require the original admitted direct-session
evidence (session ID, access deadline and account recovery revision). REST
binds it from the common extractor; the GraphQL lifecycle provider binds it
from the exact authenticated request scope. The profile transaction fences
active tenant, user and current session in that order, rejects stale or
expired evidence, and rechecks the deadline after the transactional event.
After publishing the transactional event, the service rereads the persisted
name and verifies that account authority and the proving session are unchanged.
A mismatch rolls back the update. Omitted and unchanged names cause no profile
update or event; a supplied blank name clears the name. Both admin forms send
the explicit blank instead of omitting it and display the persisted result.
Password changes share that same direct-session binding and deadline check.
The Leptos admin reports success only after an affirmative owner receipt.
Password verification/hashing occurs before the independently persisted clock
admission and tenant -> user -> session locks. The locked hash and original
recovery revision must both still match. The original access ceiling is
checked after password replacement, revocation of other sessions and delegated
OAuth credentials/codes, mailbox challenge deletion and outbox persistence;
the password write itself advances the revision and preserves the proving
session. PostgreSQL proving-session admission reserves ROW EXCLUSIVE NOWAIT
before locking the proving row for password replacement, authenticated email
confirmation and bearer-authorized revocation. Profile updates and email
challenge issuance need only ROW SHARE NOWAIT: they do not upgrade the
session relation for bulk revocation. This is a self-service effect fence,
not global cancellation of admitted requests. Source regressions for relation
admission and contention are authored, unrun.

REST and GraphQL active-session listings, and the REST retained login
history, use the exact admitted direct-session evidence as well. They check
active tenant, active account, account revision and the proving session in
the same read snapshot as the returned rows, then check the deadline before
returning. This does not acquire session write locks or cancel a response
when revocation happens after the snapshot.

Bearer-authorized single-session and all-other-session revocation now share
the exact admitted direct-session evidence, recovery revision and original
access deadline. The owner transaction locks the user before the proving
session and target sessions, reserves PostgreSQL UPDATE relation mode
without waiting, and rechecks the deadline before commit. Unknown, foreign
or already-revoked targets still return false; a known live target must
settle as exactly one revoked row with expected persisted timestamps and
unchanged remaining fields. Suppressed or changed settlement is an internal
transaction failure. SQLite BEFORE/AFTER-trigger fault regressions cover
rollback and retry; unrun. Explicit self-revocation uses
the locked pre-write proving session. The tenant need not remain active
after admission. This applies to bearer-authorized commands, not logout,
refresh replay cleanup or OAuth RFC 7009 revocation, which retain independent
protective semantics. Source regressions authored, unrun.

Bulk session revocation retains an in-transaction receipt of exact previously
unrevoked targets and the optional excluded row. It requires the expected
affected count, checks complete expected rows in bounded ID batches, checks
the excluded row unchanged, and rejects remaining unrevoked targets.
Password change, reset, email change and administrative credential changes/
deactivation recheck the same receipt after later transactional writes and
outbox persistence. Self-service password/email changes compare the preserved
row against the original locked proving session. Final reads take no additional
row locks. Already-revoked historical rows, unrelated users and deferred
commit effects are outside this receipt. SQLite fault regressions and
PostgreSQL fixture changes are unrun.

Token-only logout observes current/previous digests in a single routing
snapshot. A later rotation cannot erase that admission: under the original
user and session fences it must revalidate the digest against current,
previous or retained history of that exact session. Fresh token-only
requests with an already older digest remain invalid. Regression source
covers a committed rotation between routing and locking; unrun.

Direct refresh and both logout paths reserve PostgreSQL session UPDATE
relation mode with NOWAIT before acquiring the exact session row. History
reads under that row lock use ACCESS SHARE NOWAIT; only an actual rotation
requires ROW EXCLUSIVE NOWAIT for history insertion, before a fresh checked
transition timestamp. Contention aborts the transaction; recovery and replay
cleanup are not required to acquire history write mode. Rotation and replay
revocation explicitly record the checked timestamp in updated_at. Recovery
leaves the persisted session unchanged. PostgreSQL contention and SQLite
source regressions are authored, unrun.

GraphQL logout now binds the direct session to the exact admitted host
scope and passes the admitted actor to the lifecycle owner. ID logout never
selects a different user from the supplied session ID; a foreign owner is
rejected before mutation. After admission the exact session may be revoked
despite expiry, account revision changes or inactive tenant/user. Both ID and
refresh-token logout share the same transactional event and revocation
timestamp write. ID logout, token logout, historical refresh replay and
single-session revocation share an exact scoped revocation write and full-row
settlement check; logout re-reads after transactional event persistence.
Replay alone clears the predecessor digest. Suppressed updates or unexpected
persisted rows abort, including the event write on logout. The existing
protective admission and clock policies are unchanged; this does not extend
the check to bulk revocation or deferred trigger effects at commit.
SQLite fault-injection regressions authored, unrun. Unknown/revoked no-op and
expected-ID digest/history contracts are unchanged.

Direct registration, login and refresh preserve final tenant-admission denial
across transports: REST returns not found; the lifecycle port returns
`TenantUnavailable`, which GraphQL maps to a generic `NOT_FOUND` without
revealing whether the tenant is absent or inactive. Source mapping regressions
are authored, unrun.
Application DB clock corroboration now lives in `rustok_auth::application_clock`.
OAuth code/refresh admission and time-based replay classification sample it
before deciding expiry; code issuance, standalone consent grants and all token
issuance/rotation/recovery writes recheck it on the same transaction before
mutation and commit. Recovery also rechecks the prepared access deadline after
insertion. The common access extractor samples the application DB after policy
resolution before returning authority, and rejects future-dated OAuth access
registrations. Credential timestamps remain host UTC; DB time corroborates
rather than extends them. Publication after commit rechecks the local latch
without another potentially failing DB round trip. Explicit revocations do not
require this clock check.

`application_clock::local_now` exposes a guarded host UTC sample for local
credential deadline decisions; it does not perform durable DB corroboration.
The application clock latch is shared with retention within one process,
assuming a single trusted application primary; it is independent of the
JWT authority latch. Slow/inconclusive DB observations deny the operation
without asserting a discontinuity; observed faults remain sticky. Application
timestamp SQL reads and checked JWT authority loads enforce the remaining
one-second observation deadline while awaiting IO, including pool acquisition.
The full application clock admission and late observation also share one
original one-second budget across source-floor reads, pool acquisition,
singleton locking, validation, floor writes and independent commit. The
budget is not restarted after locking or between source and writer samples.
Unmanaged read-only observations use the same outer budget. A timed-out or
late-polled future cannot provide admission evidence. The local clock is
still checked after the wait; cancellation during an uncertain application
or witnessed commit retains its sticky fault behavior. This is a caller-side
deadline, not proof that a database statement was cancelled on the server.
Time-sensitive JWT authority CAS mutations have their own original
one-second budget across pool acquisition, locks, fresh clock observation,
CAS, checkpoint write and both commits. Other domain transaction phases
and emergency raw revocation are not covered by this deadline. Focused deadline cancellation
and exhausted application-pool regressions are authored, unrun.

Committed application admission now persists host and database high-water
marks in the trusted application primary before selected operations. The
independent transaction survives domain rollback; in-domain observations
check but do not advance the durable floor. This is partial cross-restart
protection, not a proof against rollback of the primary or of time observed
only after the last committed admission. See the clock discontinuity ADR.
Direct registration/login/session creation and refresh/recovery now use the
same application DB observer and live credential clock at the mutation and
pre-commit boundaries. Login lockout admission uses checked time; failed
attempt bookkeeping corroborates DB time without requiring a signing lease.
Every failed-attempt transition reads back the exact account recovery state
before commit, including the failure count and lockout deadline; expired
lockout markers are cleared. A trigger-suppressed or rewritten update aborts
rather than silently weakening lockout.
Future session creation or rotation evidence cannot authorize refresh or
trigger a time-based replay revoke. New session timestamps share the checked
host timeline. Direct access signing returns its exact NumericDate deadline,
bounded by the persisted session expiry and absolute cap. New direct sessions
also persist the earlier of the configured sliding TTL and the absolute cap,
rather than storing a deadline that cannot be used. Login and registration
construct the expected complete session birth from intended identity, digest,
metadata and database-precision timestamps, independently of INSERT RETURNING.
Re-read before signing and again after event persistence. Login binds the
locked account to the originally verified user ID, hash and recovery revision;
verify the expected credential state, login timestamp and lockout reset before
issuance and after outbox writes, including the database-owned revision bump
for rehash. Registration verifies validated new-account input and exactly one
physical Customer membership at the same boundaries. A mismatch aborts the
owner transaction; no new lock or deferred-trigger guarantee is introduced.
SQLite fault regression source is unrun. REST session lists and
login history, and the GraphQL/native lifecycle session projection, report
that same effective expiry, including for existing rows with a longer stored
sliding deadline. Self-service active lists reserve the first slot of the
bounded result for the already validated proving session in the same read
snapshot. The remaining rows are ordered by creation instant then ID, excluding
that session before applying the remaining limit. SQLite compares normalized
instants rather than offset-bearing text, and active lists conservatively
recheck exact model liveness after SQLite's millisecond-resolution filter.
The active REST and GraphQL lists accept an optional `after` session ID from
the previous page. The proving session repeats on every page and does not
serve as a cursor. The owner resolves the boundary under the same tenant and
account in the same read snapshot, including retained expired or revoked
rows, then seeks by the same normalized creation instant and ID ordering used
for the list. A missing, purged, foreign, or current-session cursor is a
validation error; restart from the first page. Pages observe live state, not a
frozen snapshot across requests. A bounded request can use one extra row to
detect the next page without an account-wide count.
REST login history keeps chronological ordering without pinning a row or
excluding expired or revoked sessions. Unparseable creation instants are excluded on SQLite;
near-boundary rounding can conservatively shorten the active page. Existing
history and retention rules are unchanged; no
legacy data rewrite is required for credential admission or presentation.
Source regressions for the persisted cap and effective expiry are authored,
not executed. Both response lifetimes are measured after commit, and a closed local gate or elapsed
deadline suppresses publication. Other recovery mutations still require coverage.

Auth retention is now owned by `rustok_auth::retention`. Both the daily sweep
and session-only CLI corroborate fresh application DB wall time with bounded
host samples before any deletion and again before commit. They use one fixed
cutoff derived from the earlier observation minus two seconds; an inconclusive
sample aborts, a detected clock fault is sticky for the process, and any
pre-commit failure rolls back the full sweep. The CLI observes the same 30-day
session horizon as the worker, including cascading refresh evidence, and
rejects dry-run. The worker preserves its existing 120-day OAuth family/code
windows and complete-lineage predicate.
SQLite compares normalized expiry instants for all retained Auth artifacts.
Unparseable expiry values retain the row and, for OAuth, the entire family;
linked authorization-code and invite receipt evidence remains protected.
The existing strict retention cutoffs and inclusive email-change expiry are
unchanged. Mixed-offset and invalid-expiry source regressions are unrun.
PostgreSQL also retains nonfinite expiry values and entire OAuth families
containing such values. The global sweep uses transaction-local
`row_security = off` to reject policy-filtered reads or writes, not to bypass
RLS. Incomplete evidence visibility rolls back the sweep. PostgreSQL source
regressions are unrun; the RLS denial case requires a non-BYPASSRLS,
non-superuser schema-owning test role. The shared application clock guard
is independent of JWT signing lease availability: the CLI does not need signing
material.
The same bounded-clock assumptions apply; a fresh process with coherently
incorrect host and DB time is not protected. No durable time watermark exists.
Source regressions are authored, not executed.

Re-granting consent durably revokes existing access and refresh credentials
and invalidates pending authorization codes for the same app, subject and
tenant. Manual and first-party manifest policy changes invalidate the app's
tokens, pending codes and consents atomically; presentation edits and
equivalent policy sets do not. Restoring a prior policy cannot revive those
credentials. Source regressions remain unrun. Exchange rejects codes older than current consent and
rechecks the refresh grant under the app lock before persisting prepared refresh
credentials. The original 90-day refresh-family cap now bounds newly issued
access and refresh registrations; prepared deadlines are checked under lock,
and delegated token responses report remaining whole access-lifetime seconds.
OAuth refresh replay grace requires matching committed rotation timestamps,
valid creation/expiry ordering and nonnegative elapsed duration less than 30
seconds. Ordinary revocation is not rotation evidence. Source regression
definitions are unrun. Refresh descendants also require committed root
rotation evidence, matching consent/code identities and root-bounded scopes.
A family with multiple unrevoked refresh branches, including expired ones,
fails closed under the mutation lock, matching the database uniqueness rule.
A live predecessor or recovered successor must be the exact sole unrevoked
head; a foreign or inconsistent head cannot authorize issuance. Recovery
rechecks that persisted head after registering the access token and before
commit, rolling back if the refresh head changed. These checks are admission
and transaction-settlement fences, not atomic revocation of a delivered bearer.
Expired-fork and recovery-write fault regression sources are unrun.
OAuth issuance reads back the complete prepared access and refresh rows
after both inserts and before the final clock check and commit. Code exchange
also verifies the exact consumed code; rotation verifies the predecessor's
consumption and revocation markers, and recovery verifies its unchanged
predecessor and newly registered access row. Expected newly written times
are compared at PostgreSQL microsecond precision or exact SQLite precision;
existing persisted facts are compared exactly. Missing or changed rows abort
the transaction, including successful statements with inconsistent effects.
This is transaction-local evidence, not protection against later revocation
or privileged changes after commit. Settlement fault and precision regression
sources are unrun.
Proof-bound OAuth refresh recovery is source-wired at the token endpoint.
Clients may retain the original refresh bearer and an independently generated
secret singleton `x-rustok-refresh-retry-key` (64 lowercase nonzero hex).
Retry the same request with the same scope and proof within 30 seconds.
Only a matching live successor is returned; a fresh access row is registered,
without another refresh row or expiry extension. Wrong proof, changed scope,
revoked successor or elapsed grace fail closed. An admitted recovery that
outlasts grace fails without revoking the lineage, including loss of tenant
or client admission and a failed consumption CAS. A newly presented stale
bearer outside grace still triggers replay revocation even with a retry
proof. Source regressions unrun. The existing CORS
allowlist covers the header and the HTTP edge marks it sensitive before
tracing for both direct and OAuth refresh. SDK adoption, generated reference
verification, compilation and PostgreSQL
lost-response/concurrency evidence remain pending.

## Canonical OAuth family identity

The token model has a non-optional family UUID. The cutover migration
materializes old NULL self-roots, rejects missing/inconsistent roots or
multiple unrevoked refresh branches, then enforces immutable root identity
and a partial unique index. PostgreSQL uses NOT NULL and a deferred root FK;
SQLite uses equivalent write and root deletion guards. Fresh issuance inserts
the refresh root before its access registration in the same transaction.
Retention removes complete families only after the newest member's retention
deadline and keeps authorization-code replay evidence while linked rows exist.
Stop older hosts before applying the migration. Source regressions and the
registered backfill fixture are unrun; existing corrupt history requires
explicit operator repair, not automatic reassignment.

## Direct session concurrency

The host uses user-before-session locking for direct refresh (including history-only
recovery and replay) and bulk self-service revocation, matching credential changes.
Refresh revalidates the digest and subject under the locks. Bulk self-service
revocation requires a still-active current session. SQLite acquires its writer
at the user fence before transactional reads. Administrative and self-service
password replacements clear the old password's failed-login counter and
temporary lockout without changing account status. Password reset retains
the same lockout-clearing behavior. Administrative credential mutations and
password reset reuse the lifecycle's tenant/user-scoped bulk session
revocation; the shared writer updates both revocation and modification
timestamps and does not rewrite previously revoked rows.
The bulk session writer takes the caller's checked transition timestamp.
Password replacement/reset, email change, administrative credential changes
and bearer-authorized session revocation no longer sample an independent
wall clock for session invalidation. Password epochs, session revocation and
OAuth invalidation share the same transition instant where applicable.
Independent logout and replay protection contracts are unchanged. Source
regressions for timestamp equality are unrun.
Compound OAuth revocation, consent replacement, first-party manifest policy
updates and user deactivation require a concrete caller-owned
`DatabaseTransaction`, not a generic connection. Owner fences, transaction-local
RLS admission and dependent writes therefore cannot accidentally run in
separate autocommit statements. A SQLite regression injects a failure during
code invalidation after token revocation and verifies explicit rollback,
then successful retry and idempotence. Source regression unrun.
Email-change issuance and authenticated confirmation bind the exact
GraphQL host-admitted direct-session credential, including the original
access deadline and recovery revision. UUID-only or non-direct authority
is insufficient. The revision is compared under the user fence and the
original access deadline must fit within the locked session's effective
lifetime. Recheck that proof before challenge replacement, mailbox mutation,
and transaction settlement (including challenge-consuming error branches).
The mailbox write itself advances the revision; the pre-write proof is
retained for the final deadline check. Token-only confirmation keeps its
separate one-time challenge authority and revokes all sessions. The
GraphQL schema is unchanged; there is no separate REST email-change route.
Source regressions for stale revision, expired access and excessive access
ceiling are authored, unrun.
Email-change confirmation now locks the user and optional proving session
before the exact challenge. Issuance, confirmation and reclamation reject
policy-filtered PostgreSQL reads/writes; challenge writers reserve the DELETE
relation mode and lock exact rows NOWAIT. Password replacement/reset and
administrative account changes use the same tenant/user-scoped invalidation
helper. A busy challenge aborts the owner transaction; unrelated reservations
are not locked. The PostgreSQL source regression covers relation/row contention,
rollback, isolation and idempotence; unrun.
Auth outer transaction settlement uses one commit attempt and maps an
unconfirmed commit to a terminal internal failure, not a pre-commit database
conflict or a confirmed rollback. Static operation labels identify the
boundary without logging driver details or credentials. No automatic replay,
compensation, success response, or post-commit action follows an unconfirmed
commit. Existing proof-bound refresh recovery remains a separate fresh
request; this does not add general idempotency or resolve a lost COMMIT
acknowledgement. Source regression for error classification is unrun.

## Cookie session transport admission

All four cookie-session POST operations (login, register, refresh and logout)
require exactly one `x-rustok-session-request: 1` marker. This extends the
existing refresh/logout CSRF barrier to session establishment and replacement;
the browser must still respect same-origin/CORS policy. Explicit JSON bearer
REST and GraphQL are unchanged. The Leptos cookie adapter and Next admin
server-side session creation send the marker. Upgrade cookie clients together
with the server; older clients without the marker receive a bad request.
Native cookie transport disables redirects before any redirected request is
sent; invite acceptance shares that transport, including the browser
SameOrigin/NoStore/redirect-error policy. Source redirect regression covers
302, 307 and 308, unrun.

## Account recovery revision

Password reset, email verification and successful email change re-read the
expected account authority after mutation and outbox writes, before the final
clock/credential checks and commit. Exact recovery revision, mailbox, status,
password hash/epoch, verification state and lockout state must match; newly
written timestamps use the database's supported precision. Reset clears
lockout in its conditional password write. Verification idempotence preserves
the locked original timestamp and revision. Email-change deletion checks
the digest is absent, including after successful confirmation's outbox write.
A settlement mismatch is a terminal internal failure of the transaction,
not a new grant or a confirmed commit; no automatic replay is introduced.
SQLite AFTER-trigger rollback regressions for reset, verification and
email-change challenge reinsertion are authored, unrun. Invite acceptance verifies the exact consumption receipt
before linking and after outbox writes, retains the original issuance
ledger, and checks the new account against validated input and exactly one
tenant-scoped target role. Administrative account creation shares the
account/role settlement check. Admin-created accounts and accepted invitations
now dispatch verification after commit when email verification is enabled;
administrative email changes dispatch a new challenge and notify the previous
mailbox only when that mailbox was verified. Activating an existing inactive, unverified
account also dispatches a fresh challenge. Administrative verification dispatch
uses the post-trigger settled user row, so the token carries the current recovery
revision rather than a stale UPDATE RETURNING snapshot. Server settings reject
email verification when SMTP delivery is disabled. Runtime SuperAdmin bootstrap
uses the live AuthConfig password-length policy; installer bootstrap retains
the platform floor. Administrative password/email/status replacement verifies
the expected credential authority after outbox writes,
using the locked predecessor and one revision advance per compound write.
The final check re-reads only the already locked target after any durable
generation reservation. Lost-membership rollback and missing/changed receipt
regressions are authored, unrun. Administrative update verifies an explicitly
requested role (including a no-op) against exactly one physical tenant role
membership after outbox writes, not a hierarchy fallback. Account deactivation
verifies the expected inactive account and exact revision (no bump on an
already-inactive account). Both paths recheck revoked direct sessions,
delegated OAuth tokens, unused authorization codes and pending email changes
after outbox writes, using the existing owner fences and ordinary reads of
previously accessed relations. No fresh row locks after durable generation
reservation. The last-active-SuperAdmin admission guard remains unchanged;
this slice does not certify every possible cross-user or deferred trigger
side effect. An SQLite outbox-trigger regression for restored session state
checks rollback of account deactivation, durable generation and event, then
successful retry after removing the injected fault; authored, unrun.


Before dispatching a recovery email, the tracked host task independently
admits application time after account/challenge reads, then revalidates
reset/verification JWTs using the live keyring or checks the committed
email-change validity window (inclusive creation, exclusive expiry). The earlier local latch check does not substitute
for the final durable admission. Expired credentials,
clock failures and invalid JWTs skip the sender and count as skipped sends.
Old-mailbox security notifications are not credential-gated. Administrative
user creation and email replacement use the same post-commit task boundary:
new unverified accounts receive a verification challenge, admin email changes
challenge the new mailbox and notify the previous mailbox only when it was
verified. This is a best-effort pre-sender check, not delivery-time validity
or durable email recovery. Before invoking the email sender, the host re-reads the active account and
checks the JWT's exact recipient, tenant, user and recovery revision. Reset
also checks its password-hash MAC; already-verified accounts skip verification
mail. Email-change dispatch reads the exact tenant/user/target/digest challenge
and its owner in one statement, reuses the confirmation binding, and never
extends the committed expiry. No account locks are held during SMTP; a change
after the read can still make a link stale. Confirmation remains authoritative.
Source regressions are unrun.

All JWT issuers, including reset, verification and invite, sample the live
credential clock before preparing claims and recheck it after RSA signing.
Reject backward time or an elapsed exclusive signed whole-second expiry;
this does not extend the deadline or replace application-clock admission.
Reset, verification and invitation acceptance revalidate the JWT against the
live keyring after blocking work and before commit; issuance also revalidates
its invite JWT before commit. This is not atomic with key revocation or commit.
Future-dated invite ledger rows and opaque email-change challenges fail closed.
Already consumed invitations are rejected before password hashing and again
under the ledger fence. No claim or key format changes; regressions authored, unrun.

Password-reset and email-verification JWT subjects bind the exact account ID,
mailbox and database-owned monotonic `recovery_revision`. Password reset also
retains the existing password-hash MAC binding. A user-table trigger advances
the revision on changed email, password hash, status, tenant or removal of
mailbox verification; unchanged/profile updates and initial verification do
not advance it. Both issuance and confirmation use the persisted revision;
confirmation rechecks it under the user mutation lock and in its conditional
write. Old subjects without the revision fail closed. Stop older Auth writers,
apply the platform migration and request fresh links at cutover. See
[the recovery revision ADR](../../../../DECISIONS/2026-11-26-auth-recovery-revision.md).
Stored email-change challenges now bind the same revision, including the
pre-reauthentication snapshot comparison at issuance. Confirmation fails
closed on a missing or changed revision. The Auth migration removes legacy
pending requests instead of backfilling a revision they never proved.
Issuance reclaims expired or account-invalid reservations for the requested
mailbox under the previous owner's mutation fence, in a separate transaction
before the requester is locked. It re-reads the exact challenge identity;
live reservations are never removed. Concurrent replacement after preflight
can still cause a unique-index conflict and require retry. Broad expiry
cleanup remains with the retention worker. Reset, verification, email change and invite
acceptance recheck deadlines after transactional side effects and before
requesting commit; email-change confirmation also rechecks the proving
session. Recovery now uses the shared corroborated application clock and
commits an independent admission sample; later checks also persist their
observations when the independent application clock writer is configured.
Neither mode guarantees database commit-time deadlines.
Source regressions and PostgreSQL/SQLite migration execution remain pending.

## Direct session refresh history and recovery

The host records each rotated refresh digest and timestamp in
`session_refresh_history` inside the refresh transaction. The session remains
the tenant and revocation authority; replay outside the exclusive 30-second
per-token grace revokes the live lineage. The previous-token columns are a
last-rotation projection for recovery and logout with a stale cookie, not the
replay authority. History cascades on session deletion.

An optional secret `x-rustok-refresh-retry-key` header (one nonzero 256-bit
CSPRNG value in exactly 64 lowercase hex characters) is accepted by raw and
GraphQL HTTP refresh. Cookie REST instead derives the proof from the
Auth-issued HttpOnly envelope and rejects explicit retry headers. Auth uses the independent host
MAC root with the distinct HKDF/HMAC purpose `session-refresh-retry` to derive
one opaque successor per tenant, session and operation key. The host checks
the derived digest against current state and immutable rotation evidence.
Only the immediately previous credential with the matching proof may recover
the current successor during grace; a retry with the already-updated cookie
and the same proof also returns it. Both paths recheck the immutable rotation
time after history lookup, before commit preparation and after commit. An
admitted retry that outlasts grace conflicts without revocation; a new
historical presentation outside grace still revokes the lineage. Refresh cookie
lifetime is recomputed after commit; an already committed rotation may return
an expiry error if commit consumed its remaining lifetime. Recovery never changes rotation history
or extends the refresh deadline; it issues a fresh access token with
current authority. Missing or incorrect proofs do not allow historical
refresh. Proof reuse cannot resurrect a historical digest. Unrecoverable
duplicates return REST 409 / GraphQL CONFLICT. No proof or plaintext token is
stored, and the key must not be logged.

Rotation constructs the expected full session from the locked predecessor
and the exact intended digest, timestamps and deadlines at database precision.
After RBAC resolution and signing, re-read that exact tenant/user/session and
its outgoing history row before the final clock and commit checks. Recovery
uses the unchanged locked session and admitted predecessor evidence, including
the matching rotation projection. A mismatch is an internal failure and
rolls back the rotation and digest/history effects. This is a pre-commit
postcondition, not verification of arbitrary deferred triggers or all
historical witnesses. SQLite AFTER-trigger rollback and same-proof retry
regression source is unrun.

Clients must generate and retain an independent secret before the request,
reuse its proof only for that attempt, and discard it on resolution. A BFF
may retain an independent CSPRNG login seed in an HttpOnly envelope and
derive a separate generation-bound proof from that seed. The cookie-session
REST owner now issues and derives the proof from its token/seed envelope;
Next Admin relays it unchanged and direct Leptos CSR uses the same cookie
with a bounded origin-wide browser Web Lock and one ambiguous refresh retry.
The shared Leptos native/SSR BFF retains its raw REST proof scheme.
No browser-readable secret storage or new database state is introduced.
Standalone Storefront SSR composition, Next Storefront and mobile integration,
stale client projections and all mounted runtime verification remain pending.
See [the ADR](../../../../DECISIONS/2026-11-26-session-refresh-retry-proof.md).

## Credential diagnostic confidentiality

GraphQL credential inputs (including password-reset requests) and bootstrap
identity requests use explicit redacted `Debug` implementations, including
identity fields on those inputs. OAuth browser authorization, consent and
token-exchange request diagnostics omit raw redirect URIs, state, PKCE
evidence and the CSRF confirmation proof where applicable. This applies to
both normal and pretty Debug formatting; wire fields and credential validation
are unchanged. Auth GraphQL rate-limit rejection and backend-failure diagnostics
record only whether a client-selected operation name is present, not its text.
Source DTO regressions remain unrun pending maintainer verification. This does
not certify unrelated raw request-body logging or downstream transport
diagnostics.

## Auth lifecycle transport error parity

The typed lifecycle port preserves credential failures instead of downgrading them to input validation. Invalid or expired verification, invitation, reset, email-change and refresh credentials map to `UNAUTHENTICATED` in GraphQL, matching REST authentication failures. Duplicate email and policy validation map to `BAD_USER_INPUT`; tenant admission remains generic not-found. Regression coverage locks the verification/invite/duplicate-email GraphQL error codes.

## GraphQL credential throttling

The Auth-owned rate-limit extension charges each distinct root credential mutation
response key in the selected operation. Different aliases are separate charges;
merged selections of the same field are not. Root fragment traversal is iterative
and each named fragment is visited once per operation, even before schema validation.
The normal GraphQL validator still rejects invalid documents. REST and GraphQL
share an IP-only Auth namespace budget; authenticated password change, logout,
`revokeSession` and `revokeAllSessions` also consume it. Tenant, actor and mutation
names do not partition the budget. Backend-failure semantics remain unchanged.
The session-revocation alias and fragment regression is authored, unrun.
The Leptos password-reset request and current-user adapters consume these
owner error codes rather than localized messages. They preserve 429 for
`AUTH_RATE_LIMITED` and 503 for `AUTH_RATE_LIMIT_BACKEND_UNAVAILABLE`, whether
the error is reported in GraphQL metadata or in the HTTP status itself.
Unknown GraphQL errors do not become unauthenticated based on message text.
The Leptos password-reset and current-user GraphQL transport also refuses
redirects and omits browser cookies, rather than carrying Auth inputs or
credentials through an implicit second request. No redirect fallback is added.
Source regressions are authored, unrun.

The host selects the Auth budget from mounted REST route declarations and the
Leptos server-function registry, before dispatch and using the original trusted
request IP. REST session revocation uses Axum's matched route template; an
unregistered suffix does not inherit the Auth budget. The GraphQL WebSocket
upgrade uses the same Auth budget, independently of its operation policy.

New native credential functions belong under `/api/fn/auth/` and their
registered POST paths are included automatically. The current-user read,
general GraphQL relay and unrelated or unregistered API paths keep the
general API budget. The existing `/api/fn/admin/change-password` path keeps its
Auth budget when registered. Native relays and the upstream REST request keep
independent admission; OAuth keeps its own namespace. Source regressions cover
registered and unregistered routes and the shared client-IP bucket; unrun.

## Responsibility Zone

`rustok-auth` owns authentication, OAuth, credential, token, and user-lifecycle
contracts. Host applications own transport extraction, persistence adapters,
and composition, but must not duplicate auth policy or token semantics.

## Integration

- depends only on `rustok-core` and common libraries, without dependency on `rustok-rbac`;
- used by `apps/server` for REST, GraphQL, session lifecycle and user-management flow;
- `apps/server/src/controllers/auth.rs` remains an HTTP adapter over auth-owned DTOs and lifecycle ports;
- `apps/server` checks registry wiring and GraphQL security hints against `AUTH_USER_PERMISSIONS`, so the host layer does not diverge from the auth-owned permission surface;
- `apps/server` implements ports on top of existing auth lifecycle/OAuth services and registers providers in shared runtime extensions; GraphQL and native `#[server]` adapters must consume one provider per boundary;
- publishes admin pages via `crates/modules/rustok-auth/admin` with `ui_classification = "admin_only"`; the separate [`ui` client capability](../ui/README.md) supplies one shared session boundary to both Leptos hosts without adding a storefront route;
- email delivery and transport wiring remain the responsibility of the host layer and adjacent modules.

## Config Lifecycle Surface

The executable host assembles `AuthConfig` only through
`build_auth_config_from_document`, which consumes the mandatory complete
generation-bearing file. `AuthSettingsOverrides` is policy-only: issuer,
audience, refresh TTL and password policy cannot select or supply JWT keys.
There is no default AuthConfig constructor, algorithm selector, symmetric
JWT signer or alternate key source. Unknown algorithm and key-source fields
fail deserialization. The complete generation-bearing document is the sole
production source of JWT material.

 and signs and verifies a probe at
startup. Malformed or mismatched key pairs therefore fail configuration assembly
before the server accepts traffic.

## Token Lifecycle Surface

The canonical set of auth-owned token helpers:

- access tokens: `encode_access_token`, `decode_access_token`;
- OAuth access tokens: `encode_oauth_access_token`;
- password reset tokens: `encode_password_reset_token`, `decode_password_reset_token`;
- email verification tokens: `encode_email_verification_token`, `decode_email_verification_token`;
- invite tokens: `encode_invite_token`, `decode_invite_token`.

The server password-reset consumer accepts only the credential-bound path. The
token subject includes a keyed fingerprint of the password hash present at
issuance, confirmation compare-and-swaps that exact hash, and all sessions are
revoked in the same transaction. There is no unbound reset execution fallback;
replay after the first successful password change fails closed.

Special-purpose tokens contain a strict `purpose` claim, use common JWT validation
`issuer`/`audience` and normalize email-subject to lowercase before issuance.
The host layer (`apps/server`) must publish transport endpoints only through these
helpers, so that invite/reset/verification flows remain auth-owned.

## Runtime Permission Set

The canonical set of permissions owned by the auth module:

- `users:create`
- `users:read`
- `users:update`
- `users:delete`
- `users:list`
- `users:manage`

When adding, removing or renaming permissions, update `AUTH_USER_PERMISSIONS`, `AuthModule::permissions()`, server registry/security tests and this document in a single increment.

## Incident Response

Primary owner for auth/JWT/RBAC incidents — Platform security/auth on-call. Escalation path: owner of `crates/modules/rustok-auth`, then owner of the server API surface.

On auth degradation:

1. Check `/health/ready`, `email_backend` and recent auth/API errors without logging secrets, reset/invite tokens or refresh tokens.
2. Verify effective `AuthConfig`: all four RSA key pairs and purpose isolation, issuer, audience, TTL bounds and production policy.
3. If the issue relates to email reset/verification delivery, escalate also to the owner of host email transport.
4. If the issue relates to RBAC, verify `AUTH_USER_PERMISSIONS`, server registry/security hints and actual transport guards.
5. After rollback preserve evidence: artifact id, config snapshot without secrets, affected flows, health snapshot and list of revoked/rotated credentials if rotation was performed.

## Verification

- `cargo xtask module validate auth`
- `cargo xtask module test auth`
- targeted server tests for auth/RBAC contracts when changing runtime wiring

## Related Documentation

- [README crate](../README.md)
- [Implementation Plan](./implementation-plan.md)
- [Manifest Layer Contract](../../../../docs/modules/manifest.md)

### Leptos client transition ownership (source only)

The shared Auth UI provider holds one browser lock through the full CSR/hydrate
transition and publishes one epoch-tagged user/session pair. Foreign browser
epoch changes invalidate usable projections, refuse stale cookie intents and
suppress native credential fallback. Successful same-lineage peer refresh can
reconcile the retained verified identity under the existing lock. This is a client consistency fence, not backend
authorization or an expected-lineage server precondition. See [Auth UI](../ui/README.md)
and the [implementation plan](./implementation-plan.md). Mounted browser
verification and noncooperating response ordering remain open. Concurrent cold
startup is source-wired under the existing lock with mount-pinned tenant/epoch;
a changed discovery witness forces previously verified peers to prove expected
lineage. A matching confirmed peer logout offers sign-in without
verified guest admission; completion notifications follow local publication.

### Expected session lineage (source only)

The optional singleton `x-rustok-expected-session-id` canonical non-nil UUID
is checked by raw/cookie REST refresh/logout and GraphQL HTTP refresh.
Mismatch is a conflict before mutation, including historical reuse revocation.
Expected logout requires possession of a digest of the exact tenant lineage
(current, previous or retained history), not merely knowledge of the ID.
Leptos retained-session transitions and Next Admin's Auth.js-bound session
forward the precondition. Startup discovery and delayed response ordering
remain separate concerns. See the [recovery ADR](../../../../DECISIONS/2026-11-26-session-refresh-retry-proof.md).

### Next Admin confirmed logout (source only)

The Next Admin host owns signout admission; the Auth.js catch-all never
forwards generic signout. Same-origin POST carries the expected lineage from
the displayed session. The owner confirms matching refresh revocation before
the private Auth.js cleanup helper and Rustok cookie clearing. The shared
client requires explicit success and keeps an ambiguous revocation retryable.
See the [recovery ADR](../../../../DECISIONS/2026-11-26-session-refresh-retry-proof.md).
Mounted Auth.js route/cookie behavior and late or partial response recovery
remain unverified; this is not distributed atomic cookie delivery.

OAuth token writes verify the active tenant before committing. Code exchange,
refresh rotation, and refresh recovery also reread the locked account and
consent after writing tokens. If a write changes that authority, the
transaction rolls back rather than consuming the original credential and
only discovering the change during response publication.

## Witnessed authority clock floor

The existing authenticated rollback-witness checkpoint now includes a
nonnegative authority DB millisecond floor. Checked authority reads
commit its advance before returning; time-sensitive mutations recheck
under both locks. Checked zero-row CAS operations retain the clock evidence
without incrementing the ledger revision, while emergency key revocation preserves the floor
without relying on clock health. A checked CAS starts its deadline before
either pool or singleton lock, reuses that sample for the locked clock
check, and rechecks the budget before a state-changing witness commit.
Timeout before commit does not itself fence a healthy witness; interruption
during an uncertain commit retains the existing shared witness fault
latch and closes installed leases. Confirmed but late results are refused,
and durable state is not rolled back merely because the caller timed out.
The unwitnessed development CAS is also bounded but has no independent
commit witness. The independent clock latch still fences installed leases.
The exhausted-pool regression covers both pools and is authored, unrun. Stop old binaries and drain leases before
first use of the extended checkpoint format. See the clock and witness
ADRs for legacy enrollment, recovery and remaining limits. This does
not persist every application or request-path observation. Source-only
regression evidence; WAL and contention costs remain unmeasured.

## Independently committed application observations

The host and session cleanup CLI configure a dedicated clock writer pool on
the same PostgreSQL primary; late verified observations commit separately
from domain transactions. PostgreSQL pins the startup routing identity and
checks the source floor before sampling; routing mismatch or observed DB
rollback fences locally. Migration `m20261201_000001_preserve_auth_application_clock` preserves
the application singleton and both independent millisecond floors across
ordinary DML: no deletion, reinsertion, PostgreSQL TRUNCATE, SQLite REPLACE,
or decrease of either value. Equal values remain valid for writer reservation
and millisecond-resolution samples. Migration validates existing state without
resetting it. Forward-only manual changes can still deny availability; they
are not supported time observations. The separately provisioned SQLite
sidecar is not migrated by this application migration. Privileged DDL and
backup rollback remain outside the guarantee; source regressions unrun.
SQLite optionally uses an offline-bound distinct
persistent file, never another writer to the application file. The actual
sidecar transaction requires FULL/EXTRA sync and persistent journal or WAL;
MEMORY/OFF journaling is refused. Unbound
SQLite and unmanaged embedders retain admission-only durability. See the
[clock ADR](../../../../DECISIONS/2026-11-25-jwt-clock-discontinuity.md) for
sidecar provisioning, fail-closed behavior and limits. Exact commit-time
expiry, full request-path JWT and WebSocket observation coverage, clock-store
rollback, throughput and runtime evidence remain open.

## Final credential publication fences (source only)

Direct session responses retain original signed and persisted deadlines and refresh-recovery grace through REST, cookie and lifecycle provider adapters. Revalidate the exact access JWT against current key eligibility and recompute remaining TTL before publication; never extend a previously computed TTL. A single joined committed-state read at those adapters also checks active tenant and user, original recovery revision, retained email verification (when originally verified), exact session ownership, live session deadline and current refresh digest. A superseded response is refused as already rotated without running replay detection or revoking the successor. This check is read-only and does not retry or undo the issuance commit; a read failure can withhold an already committed result. Registration with an unverified email remains supported. Login lockout is not a general revocation of existing sessions. OAuth publication now also observes a fresh coherent committed-state snapshot (PostgreSQL repeatable-read/read-only, SQLite read transaction): active tenant/client and unchanged authenticated identity, current grant/scopes, subject/password epoch and required email verification, exact consent generation, exact access and refresh rows and sole unrevoked refresh head. Proof-bearing recovery rechecks the actual committed successor rather than its uninserted prepared model, preserving the original grace/deadline. This read-only check can withhold an already committed result; it never retries issuance or invokes replay revocation. No locks are held across response delivery; revocation after the snapshot remains possible. OAuth regressions for recovery publication, superseded successor rejection without family revocation, and password epoch changes are authored, unrun. Common access admission revalidates the original JWT after asynchronous policy resolution. GraphQL WebSocket uses the earlier wall/monotonic deadline, latches observed expiration, and checks local key eligibility before publishing connection authority or sending data. These are observed checks, not atomic cancellation of in-flight socket writes or already committed mutations. Revocation can still race after the final snapshot; request admission remains authoritative. Source regressions for rotation, logout and inactive tenant/user are authored, unrun. Compilation and runtime evidence remain pending.

## Cross-replica access admission (source only)

The common direct/delegated/service resolver no longer uses the process-local
module-policy TTL cache for credential admission. It obtains current module
availability from the owner. Direct/delegated reads bracket permission and
hierarchy resolution with the RBAC-owned static membership/grant revision
snapshot and reject a changed epoch, including ABA. After policy and clock IO,
admission rechecks current tenant, account recovery revision, session or OAuth
registration and consent, and refuses lost effective capabilities. Service
credentials re-resolve current app/registration/scoped capabilities. The
original deadline cannot be extended. These are optimistic bounded observations,
not a transaction spanning all authority owners, a fence for downstream
in-flight writes, or rollback protection for the authority stores. Source
regression authored; compilation, real contention and cache-bypass evidence
remain pending.

## Transactional user administration authority (source only)

Administrative updates and deletions check the actor's live permission before
revealing that a target user or destination role is missing. Updates rely on
the tenant's email uniqueness constraint only after authorizing the target,
not on a preliminary email availability lookup. Role-only and profile-only
administrative updates also verify that credential authority was preserved
after all writes. Regression sources authored, unrun.

User creation (built-in and custom), update and deletion now lock the persisted
actor and any existing target in ascending UUID order, resolve current module
policy under the owner fence and lock the union of actor/target roles, requested
role and (for existing targets) the continuity role in role UUID order. Both the
request ceiling and live grants/hierarchy must authorize the operation; a
missing or inactive actor, or a service principal, is refused. Delegated user
requests retain their original scoped permission ceiling. Missing built-in
roles are materialized in the transaction before checking exact persisted
role grants; absent destination after the role fence is rejected. Existing
last-active-SuperAdmin continuity and transactional event publication remain
in force. This does not bind the initiating session/JWT or delegated access
registration to the write: the current admin port lacks that evidence. Other
RBAC writers, artifact grants and cross-owner lock order still require audit.
Source regressions authored; compilation and PostgreSQL contention unverified.

Administrative creation with an explicit role uses the same persisted UUID
and slug contract as assignment, for both built-in and custom roles. The
GraphQL `CreateUserInput.roleTarget` replaces the enum-only `role` field.
An omitted choice still uses the owner-managed default Customer role; a
selected role does not enter the missing-default bootstrap path. The
creation transaction rejects a mismatched destination before creating the
account. Native and GraphQL clients submit the same role selection.

### Auth credential FK admission

Migration 000007 guards PostgreSQL OAuth app tenant references, credential
app/user/tenant references, application translations, deferred family root
references, invite issuance/consumption and email-change requests. Acquire
FK-compatible KEY SHARE NOWAIT before a late FK check, in tenant/app/user/root
order where applicable. This is referential admission, not active credential
or permission authorization. Existing lineage and FK constraints still apply.
Unchanged references, metadata-only revocation and nullable user SET NULL
cascades do not acquire a new parent lock. Missing/invisible parents fail
closed; busy parents reject with SQLSTATE 55P03. Retry from a fresh transaction.
SQLite retains its serialized writer and existing guards. PostgreSQL regression
source covers contention, canonical reuse, metadata and user cascade; compile,
migration and runtime verification are pending. Session/history and broader
bulk revocation, administrative receipt and outbox ordering remain open.

SQLite migration 000008 implements the missing token user-delete cascade
(the original SQLite token table has no user FK; PostgreSQL already has the
composite user FK). The AFTER DELETE user trigger deletes exact tenant/user
non-root members before roots, retaining NULL-subject service credentials
and other users. Legacy orphan or cross-tenant lineage blocks the migration
without deleting evidence. Physical deletion only; normal deactivation and
revocation contracts remain unchanged. SQLite source regressions for cascade,
rollback, tenant deletion, identity recreation and dirty preflight are unrun.

Direct refresh and both logout paths now use the preflight digest/session ID
only as a routing hint, lock the exact tenant user before the observed session,
and re-check the exact linked identity and digest. Replay history is read only
after the session fence; logout preserves existing expiry/revocation and
expected-lineage semantics. SQLite user-before-session probe added; PostgreSQL
contention and compile checks remain unrun.

Platform migration 000010 fences PostgreSQL session tenant/user FK and
refresh-history session FK writes with KEY SHARE NOWAIT. History updates and
deletes also retain the parent when present, so retention holding a session
row cannot wait on a history writer that needs that same session. The existing
cascade remains authoritative; this does not enforce history immutability or
add a composite session tenant/user FK. SQLite is unchanged. Source regression
covers contention and owner cascade; runtime verification remains open.

PostgreSQL retention now acquires candidate OAuth applications in UUID order
with FOR UPDATE NOWAIT before any child deletion, scopes the sweep to those
apps, locks the family root and all members, and rechecks the entire expiry
horizon before deleting descendants then roots. Code replay evidence remains
until no token references it. Session/invite/recovery and code candidates
use ordered nonblocking row locks. A busy candidate aborts the entire sweep;
retry later from a fresh transaction. SQLite retains its serialized writer.
Clock cutoffs, final corroboration and all-or-nothing semantics are unchanged.
The source regression exercises app/session/member/code contention and rollback,
plus retained lineage and retry; execution, large sweeps and external DDL/direct
SQL are not certified.

Platform migration 000011 makes session ID, tenant, user and creation time
immutable and enforces tenant/user parent integrity (PostgreSQL composite FK,
SQLite insert and parent-move guards). History is append-only: UPDATE and
independent DELETE are rejected while the parent exists; PostgreSQL TRUNCATE
is denied, SQLite REPLACE is rejected for existing sessions/history. Existing
parent cascade remains valid. Migration rejects dirty scoped identities
without deleting history. Tests that age history explicitly restore the
SQLite guard inside an isolated fixture transaction. No runtime bypass.
This protects ordinary DML, not privileged trigger disabling or parent
removal outside the retention contract. Compile and runtime tests unrun.

Broad user credential revocation (password change/recovery/admin account
changes) and app credential revocation prelock exact token and pending-code
rows in UUID order with PostgreSQL NOWAIT; app revocation also prelocks
consents. No new app lock is acquired after a user lock. Existing mutation
scope and transaction rollback semantics remain; SQLite serializes writers.
Session bulk revocation now uses the same late-lock discipline: reserve the
relation in ROW EXCLUSIVE NOWAIT mode and lock live tenant/user sessions in
UUID order with FOR UPDATE NOWAIT, excluding the proving session if requested.
OAuth bulk revocation also reserves the required relation mode before each
row probe. Contention aborts the owner transaction instead of waiting under
earlier locks. PostgreSQL regressions cover row and relation contention,
scope isolation and repeat revocation. RFC 7009 family revocation, refresh
replay and authorization-code replay also share an exact-scope token writer:
its live-row predicate is identical for ordered PostgreSQL NOWAIT admission
and UPDATE. The writer retains the admitted IDs, verifies the affected
count, reads back their exact revocation/update markers in bounded batches,
and rejects any remaining unrevoked row in the same scope before commit.
A suppressed write, changed marker or missing admitted row is an error,
not successful revocation; unrelated token families are not locked.
RFC 7009 also denies RLS-filtered reads before resolving the presented token,
so a hidden registration cannot be mistaken for an unknown token.
SQLite settlement fault regressions are authored, unrun. Both authorization-code
replay entry paths use the corroborated application/credential clock under the
app fence before the token write and again before commit, matching refresh replay.
An unavailable clock aborts the transaction instead of recording an unchecked
revocation timestamp; explicit operator/client revocation retains its separate
contract. Inactive tenants can still receive protective replay revocation.
Clock-failure rollback and scoped replay regression sources are unrun.
PostgreSQL session revocation and exact/bulk OAuth credential revocation
set transaction-local `row_security = off` before their scope probes. This
rejects RLS-filtered statements instead of silently leaving hidden credentials
live; it does not bypass RLS. Owner transactions must roll back on denial.
Source regressions are unrun; FORCE RLS cases require a non-superuser role
without BYPASSRLS.
 Consent grant/re-grant (including
browser approval) also reserves the exact tenant/app/user intersection in
token, code, consent order before any invalidation. Late row or relation
contention preserves the typed database error and rejects the transaction;
no automatic grant retry is introduced. PostgreSQL writer regressions are
authored, unrun. Compile/runtime verification remains pending.

### Permanent credential identity evidence

Auth migration 000014 preserves UUID birth claims for sessions, OAuth apps,
client IDs, token registrations (including family roots), authorization
codes and consent rows. Session refresh and OAuth token/code digests are consumed permanently:
hard deletion
and a fresh UUID cannot revive a previously registered digest. These claims
have no foreign keys, survive cleanup and cascade, and roll back with failed
births. PostgreSQL claims use nonwaiting per-key advisory fences; SQLite
rejects implicit replacement of a live refresh-family member and preserves
ordinary rotation after predecessor revocation. Token/code digest and client
identity updates are forbidden. Current and historical session digests are
backfilled without conflict suppression; every successful session birth or
changed digest claims a fresh identity in the same transaction. No-op updates
and rolled-back rotations consume nothing. The independent replay history
retains its existing grace-window and cleanup semantics.
The SQLite witness table uses WITHOUT ROWID so a hidden row identity cannot
be used to replace an unrelated consumed credential claim.
Witness storage grows with credential births; no plaintext is retained.
Terminal revocation timestamps on sessions, tokens and consents, and used_at
on authorization codes, are immutable once set. Revoked OAuth token last-use
evidence cannot be rewritten to forge a rotation; a revoked consent retains
its original grant and subject. The canonical grant writer always invalidates exact-subject tokens and codes,
retires the active consent if present, and inserts a fresh UUID in the same
transaction. It never selects or revives a historical row, even after repeated
grants. Consent scopes and granted_at are immutable even while active. OAuth application reactivation is
unchanged. SQLite prevents hidden-rowid replacement on tokens, codes and
consents and implicit replacement of an active consent by another UUID.
Issued OAuth token scopes/expiry and authorization-code subject, redirect,
scopes, PKCE and creation/expiry claims cannot be modified after issuance.
An explicit session absolute deadline may be shortened but not cleared or
extended; NULL legacy deadlines can be materialized, and the runtime still
applies the original creation-time cap. SQLite rejects ambiguous changes
within its date comparison precision. Pre-cutover removed identities, reuse
of a consent timestamp under a fresh UUID, and privileged DDL/restore
remain outside that protection. Source regressions unrun.

Migration `m20261201_000002_guard_session_rotation_effect` adds update-side
session rotation integrity. A changed digest requires a live predecessor,
matching outgoing history for the same session and exact rotation timestamp,
a transition within the predecessor's recorded lifetime, and a successor
deadline bounded by the original absolute cap. The existing session expiry
cannot increase without changing the digest; a terminal session cannot
rotate or change its sliding expiry. The predecessor projection cannot be
rewritten independently (replay revocation may clear its digest). Recovery
and no-op lock reservations remain valid. PostgreSQL history visibility
uses a nonwaiting relation fence; SQLite compares normalized dates and
rejects ambiguous changed same-digest expiries. The guard does not validate
arbitrary new history inserts or retroactively repair legacy projections,
and a fabricated/backdated SQL rotation timestamp is not trusted admission.
The checked application clock and authorized owner transaction remain
mandatory. Migration preserves existing rows; SQLite and PostgreSQL source
regressions are authored, unrun.

Migration `m20261201_000003_own_session_history_birth` makes the outgoing history
birth a mandatory effect of the exact digest UPDATE, rather than a separate
application INSERT. Existing structural checks remain; new session births
cannot carry a predecessor projection, and a history INSERT must match
the newly installed predecessor and must not already exist. Cutover
rejects current/history digest overlap or an unmatched retained predecessor
projection, without silently creating evidence. The owner performs one
session UPDATE; failure or rollback of history creation rolls back the
rotation and its digest witness. PostgreSQL uses nonwaiting relation/parent
checks; SQLite verifies the required effect even under outer conflict
policies. Stop older refresh writers before applying this migration and
deploy the matching application before resuming refresh. Historical
non-projected evidence cannot be authenticated retroactively; structural
checks do not prove wall-clock freshness or authorization. Migration
`m20261201_000004_validate_session_history_witnesses` additionally rejects retained history
without a session parent or a permanent session-digest witness, and
current digests without a witness. The new rotation guard and existing
permanent witness mechanism then preserve that structural invariant.
Neither migration manufactures missing witnesses or establishes historical
ownership of a digest from its unscoped witness. Finish both migrations
before restarting refresh traffic. Source tests unrun.

## OAuth consent revocation retry admission

The authenticated host revokes consent under its existing app/user/session
fence, then prelocks exact tenant/app/user live tokens, unused codes and
active consent rows in the canonical bulk order. The SQL-only owner body
preserves driver errors until rollback admission. Core permits fresh retry
only for PostgreSQL 55P03, 40P01 or 40001 and successful explicit rollback,
with at most three attempts total. Each attempt repeats durable clock
admission, current app/user/session authorization and final credential
deadline validation. Authorization and deadline failures, unmapped storage
errors, rollback failure and every commit error are not auto-replayed. No
external effects run in the retried body. Trusted low-level calls retain
single-attempt semantics. No client contract change; source regressions unrun.

### Authorization-code consent generation

Migration 000018 stores the exact consent UUID when a consent-required
client receives an authorization code. The UUID is immutable, including
NULL on legacy codes, and is not cleared by consent cleanup. Exchange
checks the current generation at preflight and again under the existing
app/subject transaction fences. No timestamp-based backfill is attempted:
legacy unbound codes for consent-required clients must be reissued; exempt
clients keep NULL. Consent-required tokens inherit the exact UUID through
their immutable original authorization-code identity; the code must be
consumed and match tenant, client, subject and live consent. Access,
WebSocket revalidation, locked admin admission and refresh preflight/commit
reject missing or mismatched evidence even at equal timestamps. Legacy
unbound token families require fresh authorization. Existing retention
preserves codes while their families remain. Source regressions unrun.

### Invite receipt lock admission

PostgreSQL migration `m20261128_000001_fence_invite_consumption_keys` fences invitation receipt digest and UUID unique keys using nonwaiting advisory locks. Acceptance and administrative revocation reserve the global digest after role authority; ordinary receipt DML uses the same gate. Receipt ID, tenant and digest are immutable on PostgreSQL. User FK SET NULL and retention DELETE remain supported. SQLite retains writer serialization. Retention reserves explicit relation modes with NOWAIT. This slice does not certify implicit cascade locks or direct SQL deletion authority; runtime verification is pending.

Session retention now uses the earliest of sliding expiry, explicit absolute
expiry and the original creation-time cap, with the same conservative
30-day cutoff. Recent revocation, predecessor timestamps or retained
rotation evidence postpone deletion even for an expired lineage. SQLite
compares normalized instants and retains malformed evidence; PostgreSQL
requires complete history visibility and rechecks the same cutoff after
locking the exact parent/history rows. Permanent digest witnesses remain
untouched. This deliberately changes cleanup eligibility for legacy
long-sliding sessions and recently revoked expired sessions, not credential
admission or authorized tenant/user cascades. Source regressions unrun.

PostgreSQL session retention now reserves the history table's write mode and
locks the exact history of pinned expired session IDs in a fresh READ COMMITTED
statement before parent deletion. This prevents the FK cascade from waiting
on a busy history row and preserves unrelated live history. Source regression
covers rollback and isolation; compilation/runtime verification is pending.

### Invite terminal authority

Migration `m20261128_000002_preserve_invite_terminal_authority` retains permanent, globally scoped issuance and consumption SHA-256 digest witnesses, without account, tenant, email or plaintext token fields. Backfill retains existing evidence; new births and their witnesses commit or roll back together. The issuance binding, identity, expiry and receipt claims are immutable; revocation is terminal, issuer nulling requires actual parent deletion, and receipt user linkage keeps its existing FK audit semantics. SQLite rejects implicit replacement (including hidden rowid). PostgreSQL uses the existing nonwaiting digest fence and guards TRUNCATE. Prune the ledger first and only then its receipt, after the existing 30-day horizon. Tenant deletion can cascade metadata but not witnesses. A DB-time lower bound on direct DELETE is defense in depth, not a replacement for the corroborated owner retention clock. Privileged DDL, restore and pre-cutover pruned evidence remain outside this guarantee. Source regressions unrun.

### Auth parent deletion fences

Migration `m20261128_000003_fence_auth_parent_cascades` reserves child relation write modes and locks exact
referencing rows in stable identity order before PostgreSQL user, OAuth
application and session DELETE. The existing child-to-parent fences prevent
new references while the parent DELETE owns its row. A nested session cascade
also fences refresh history; invitation links still use SET NULL and OAuth
lineages retain their existing deferred family FK. An active child RLS policy
fails closed rather than assuming the visible subset covers the FK action.
Contention aborts the transaction with 55P03; retry at the owning transaction
boundary only. SQLite keeps its serialized writer. The trigger is a locking
guard, not a new lifecycle writer: it does not emit events or alter deletion
semantics. Migration source regressions are authored; PostgreSQL execution
remains pending.

### Tenant parent cascade admission

Migration `m20261203_000005_fence_auth_tenant_parent_cascade` adds the missing
outer Auth fence to PostgreSQL `BEFORE DELETE ON tenants`. It reserves all
Auth child relation write modes with NOWAIT, then locks OAuth applications,
users, sessions and nested refresh history, invitation/consumption rows,
email-change requests, OAuth tokens/codes/consents and app translations in
stable identity order. The app-before-user prefix matches delegated OAuth and
admin mutation order; session/history and receipt children remain after their
parents. Complete RLS visibility is mandatory. A busy or partially visible
child aborts the entire tenant delete with 55P03, before native FK actions can
wait on that Auth graph. Rows in other tenants are not locked.

Native FK actions remain the only writers of Auth parent/child deletion. The
trigger does not emit per-user events or invent a tenant lifecycle event.
SQLite keeps its serialized-writer model. Tenant hard deletion still has no
tenant-owned command or event-coupled service; this migration is a database
admission fence, not a new public deletion API. PostgreSQL migration/lock
regressions are authored and ignored pending the configured test database.

## Browser password reset and email verification

The Next Admin application exposes the public `/reset-password` and
`/verify-email` screens. Password-reset emails include both the signed token
and the tenant slug in their query string, so the confirmation request is
routed to the tenant that issued the token. The reset screen supports both
requesting a reset email and confirming a token with a new password.

Registration responses expose `email_verification_required` as an
account-specific admission requirement. Next Admin carries this value in its
Auth.js session, redirects unverified accounts away from protected dashboard
routes, and provides a resend/confirm screen. Missing verification claims in
legacy Auth.js sessions fail closed and require a fresh credential sign-in.
After verification, Next Admin offers a fresh sign-in with the verified
account. The public acknowledgement does not authorize revocation or an update
of the browser's existing session. Its projected verification state is unchanged
until a new credential sign-in.

The browser lifecycle proxy accepts only the four public operations required
for reset and verification. It enforces same-origin requests, bounded JSON
bodies, a fixed upstream path allow-list, and non-cacheable responses. It does
not forward browser cookies or arbitrary upstream paths.

The Next Admin lifecycle proxy and Leptos REST clients accept a final HTTP
200 and validate the expected response body before acknowledging success.
An HTTP 202 does not confirm email verification, password reset, invite
acceptance or a session transition. In the Leptos browser, public REST
verification, reset confirmation and invitation calls omit cookie
credentials in both directions; session endpoints retain their cookie
behavior. Native Leptos REST relays preserve HTTP errors by status without
forwarding response bodies. The Leptos refresh transports permit exactly one
proof-bound retry after an ambiguous network or HTTP 408/5xx result, but not
after HTTP 409 or 429. The explicit bearer REST login, registration and refresh
receipts include `refresh_expires_at` in whole Unix seconds, derived from the
revalidated persisted refresh deadline rather than a response-relative TTL.
The Leptos SSR host uses this for cookie `Expires`, including for document
snapshot rotation and recovery of a previously committed successor. It does
not serialize the refresh deadline into browser session data. Cookie-session
REST, GraphQL and OAuth response shapes are unchanged. Upgrade the Auth
backend before separately deployed native Leptos SSR hosts.
The cookie-session REST login, registration and refresh operations put the
same deadline in `Set-Cookie: ...; Expires=...`, not a relative
`Max-Age`. Next Admin copies the absolute date when reissuing the cookie
on its own path; direct browsers use the owner's header as-is. The cookie
name, envelope and paths are unchanged. Logout still uses `Max-Age=0`.
Deploy the cookie-session API and its Next Admin relay together because
their successful receipt header changes.
Leptos caps its local access deadline at the earlier of
receipt TTL and JWT expiry, and restores a near-expiry access session through
cookie refresh rather than a stale current-user query. The server remains
authoritative for signature, lifetime and session policy. Regression sources
are authored, unrun.

The Leptos verification screen refreshes an existing registration session after
confirmation. If invite acceptance did not establish a session, or that refresh
cannot be confirmed, the client does not treat the stale projection as
authenticated and directs the user to sign in.
