# rustok-auth / CRATE_API

The self-service `revoke_all_sessions` port returns the number of active
other sessions ended at the checked transition time. It preserves the proving
session. Retired, previously expired rows are verified by the owner but
excluded from this public count.

## Public Modules

`recovery_email`: trusted Auth admission, purpose-specific TTL constants and typed admission failure. The host injects the selected `TransactionalEventBus`; the owner commits or rolls back the intent and opaque event together.

`admin_mutations`, `backfill`, `bootstrap`, `config`, `credentials`, `error`, `graphql`, `jwt`, `lifecycle`, `migrations`, `module`, `oauth_app_translation`, `rest`, `tenant_admission`.

## Platform Capability Bindings

- **Core Module Registration**: Exposes `AuthModule` implementing `RusToKModule` (slug `"auth"`, kind `ModuleKind::Core`) and `MigrationSource`.
- **Attached custom fields (Flex)**: `user_flex` consumes the selected public `flex-ports` native transaction participant for User's exact locale, scoped resolved read, verified replacement/readback and explicit cleanup. Host adapters supply the admitted historical schema and user row on the same transaction; no Flex serving runtime is imported by Auth. Flex is optional; unrelated identity changes do not modify fields. Account deactivation retains them.
- **Tenant Admission Fence**: `lock_active_auth_tenant(&DatabaseTransaction, Uuid) -> Result<bool, DbErr>` is the single auth-owned backend-specific fence reused by bootstrap, lifecycle, invitation, and administrative identity writes. Missing, inactive, and nil tenants fail closed; PostgreSQL uses a shared row lock and SQLite uses the no-op update protocol.
- **JWT signatures**: direct and OAuth access tokens support RS256 and ES256; link tokens remain RS256-only. Trusted purpose and exact kid select a prepared verifier whose algorithm must match the JOSE header. No symmetric signer or verifier fallback exists.
- **JWT rollback witness**: `JwtAuthorityConfig::init_witness` and `recover_witness` are explicit offline operator paths. `open` and `revoke_key` require a matching independently configured witness and verified TLS; every authority mutation advances its authenticated checkpoint.
- **Independent JWT authority**: `JwtAuthorityConfig::from_env`, `open`, `import_offline` and `revoke_key` compose a separately pinned PostgreSQL store. Production host and trusted revocation CLI require it; startup never seeds it.
- **JWT operational metrics**: `JwtGenerationFence::operational_metrics` returns the read-only host handle `JwtOperationalMetrics`. `cluster_snapshot` authenticates the authority row; `render` samples the local gate. The trusted supervisor reports bounded reload outcomes via `record_reload`. No identity or secret is exported.
- **Emergency revocation**: `JwtGenerationFence::revoke_key` returns a `JwtRevocationReceipt` for a previously enrolled purpose/kid, authenticates the stable root and persists an irreversible ban. Trusted deployment operator use only; lease renewal enforces the ban.
- **Token & JWT Lifecycle**:
  - `encode_access_token`, `decode_access_token`
  - `encode_invite_token`, `decode_invite_token`
  - `encode_password_reset_token`, `decode_password_reset_token`
  - `encode_email_verification_token`, `decode_email_verification_token`
  - `issue_password_reset_token`, `issue_email_verification_token`: optional absolute expiry cap, under the same live purpose key gate. Signed NumericDate is never rounded up; callers must admit the original tenant/user/recovery revision. Existing encoders retain their signatures.
  - `encode_oauth_access_token`
- **Purpose-separated host MACs**: `AuthMacPurpose`, `auth_purpose_mac` (HKDF-SHA256 and HMAC-SHA256; no raw key export).
- **Credential Management**:
  - `hash_password`, `verify_password` (Argon2)
  - `generate_refresh_token`, `hash_refresh_token`
- **Administrative & Runtime Ports**:
  - `UserAdminMutationPort` / `UserAdminMutationRuntime`
  - `OAuthAdminPort` / `OAuthAdminRuntime`
  - `AuthAdminMutationContext` requires `CredentialAuthority`; `AuthAdminCredentialResolver` / `AuthAdminCredentialResolverHandle` bind admitted request identity to the owner command. `AdminCredentialRequest` is a transport-neutral projection, not authority by itself. The host verifies provenance against its valid request scope. `TrustedInternal` is not a production authenticated-port capability.
  - `AuthLifecyclePort` / `AuthLifecycleRuntime`
  - `AuthUserBackfillReadPort` / `AuthUserBackfillRuntime`
  - `AuthUserBootstrapDbWriter`, `AuthUserBackfillDbReader`
  - `VerifiedMailboxReader::read` resolves one current, verified mailbox for a trusted in-process delivery adapter. The host supplies the reader and a trusted service context with an explicit deadline and an exact tenant. Only the specified active account in an active tenant qualifies. The returned `VerifiedMailbox` redacts its address in debug output.
- **Configuration**: `AuthConfig`, `AuthSettingsOverrides`, `build_auth_config_from_document`, `validate_auth_config`, `AuthConfig::validate_production_mac_root`. `AuthConfig` policy fields are private and exposed through read-only getters; checked `with_*` builders return `Result` and reject policy changes after live-runtime promotion. Raw MAC-root extraction is crate-private; host composition opens the authority through `JwtAuthorityConfig::open_for`.
- **Process-local key rotation**: `AuthConfig::prepare_jwt_document`, `AuthConfig::into_live_jwt`, `JwtKeyringPublisher::prepare_document`, `publish`, `generation`. The publisher is host-owned, never a request capability. Only the access purpose can contain prepared P-256 keys; the independent MAC root is never JWT material.
- **Serving access signer**: `JwtLeaseReadiness::access_signing_observation` returns the answering replica's generation and, under a live lease, its exact access signer and unexpired verification-only metadata. It grants no key or mutation capability.
- **Isolated signer preflight**: `JwtOperationalMetrics::isolated_access_promotion_ready` observes an unused access verifier in the exact witnessed generation and the caller replica's sole tracked grant. No key material, granting, or publication is exposed.
- **Isolated signer activation port**: `SharedAccessActivation` is a host-injected, optional deployment capability. Its typed selection contains only the canonical expected generation and key ID. The operator transport enforces host-manage authority and a same-origin request; the port neither exposes key material nor grants the tenant authority to change the signer. Outcomes distinguish local confirmation, not started and unconfirmed.
- **Durable generation admission**: `JwtGenerationFence::new` and `admit`. The Auth-owned database singleton must admit a complete positive-generation candidate before host startup/publication. Generation zero represents only the empty ledger. The store retains authenticated metadata, never signing key material.
- **Cluster JWT lease**: `AuthConfig::into_cluster_jwt`, `JwtGenerationFence::renew`, `JwtAdmission::{Admitted, Draining, AwaitingReplicas}`. HTTP hosts gate crypto by bounded monotonic and wall-clock deadlines, with sticky clock faults, retry draining/awaiting admissions, and revoke local authority on shutdown. `JwtGenerationFence::activate` acquires a registered candidate grant before atomically exchanging the local keys and lease, then ACKs replacement for that incarnation. `JwtKeyringPublisher::lease_readiness` returns a read-only view of the same gate for host health checks.

## Domain Collaborations

- **RBAC & Identity**: Publishes canonical `AUTH_USER_PERMISSIONS` (`users:create`, `users:read`, `users:update`, `users:delete`, `users:list`, `users:manage`).
- **OAuth application references**: storage-neutral `rustok-auth-ports` publishes
  selected `OAuthApplicationReadPort` and generic native
  `OAuthApplicationReferencePort`. The Auth owner exports the native factories
  from `oauth_reference.rs`; read projections exclude credentials, active
  admission and ordered parent pins borrow the consumer transaction without
  committing it. Host admission and exact proof validation remain mandatory.
- **Database Migrations**: Applies migration history for users, credentials, sessions, refresh tokens, and OAuth application registry.
- **REST & GraphQL Adapters**: Provides serializable request/response types for auth endpoints in `apps/server`.

## Primary Public Types and Signatures

- `pub async fn lock_active_auth_tenant(tx: &DatabaseTransaction, tenant_id: Uuid) -> Result<bool, DbErr>`
- `verify_sqlite_lock_observation`: reconcile a no-op write receipt and
  the same scoped row lookup within one SQLite transaction. Conflicting
  results are storage errors, never evidence of missing authority.
- `pub struct AuthModule`
- `pub struct AuthConfig`
- `pub enum AuthError`
- `pub struct Claims` (OAuth access tokens carry durable `jti`; direct session tokens omit it and require a fresh non-nil `direct_nonce` on every issuance)
- `pub struct InviteClaims` (invitation JWTs require a unique non-nil `jti` issuance nonce; the persisted token digest remains the consumption authority)
- `pub struct OauthAccessTokenInput` (requires non-nil client and durable `token_id` that becomes `jti`; only `authorization_code` and `client_credentials` access grants are admitted)
- `pub struct UserAdminMutationRuntime`
- `pub struct OAuthAdminRuntime`

## Dependencies on Other RusToK Crates

- `rustok-api`
- `rustok-core`
- `rustok-telemetry` (optional feature `graphql`)

## Common AI Mistakes

- Generates raw JWT tokens without checking tenant claims or expiration.
- Uses plaintext passwords or outdated hashing instead of canonical Argon2 helpers.
- Circumvents `UserAdminMutationPort` by updating database credential tables directly.
- Reimplements the active-tenant lock in a host or bootstrap adapter instead of calling `rustok_auth::lock_active_auth_tenant`.

## Minimum Contract Set

### Input DTOs/Commands

- `CreateUserCommand`, `UpdateUserCommand`. Explicit role choices carry a
  `UserRoleTarget` with both the persisted UUID and slug. The owner checks
  their identity under the assignment lock. No target means the default
  Customer role on create and an unchanged role on update.
- `CreateOAuthAppCommand`, `UpdateOAuthAppCommand`
- `LoginParams`, `RegisterParams`, `ChangePasswordParams`, `RequestResetParams`, `ConfirmResetParams`
- `TokenRequest`, `RefreshRequest`, `RevokeRequest`
- All changes to public DTO fields require synchronized updates in host transports.

### Domain Invariants

- Password hashing uses Argon2id with random salt and the current owner defaults.
  Stored PHC verification admits only supported complete hashes within the
  fixed 512-byte, 64 MiB, six-iteration, four-lane and 256 MiB-pass ceilings
  described in [Auth documentation](docs/README.md#argon2-verification-resource-admission).
  Over-budget hashes fail closed; reset or rotate the affected credential.
- `hash_password_async` and `verify_password_async` use the same process-wide
  four-slot credential budget as the synchronous helpers. Async admission
  allows 32 waiters for at most two seconds; synchronous admission is
  nonwaiting. Saturation returns `AuthError::CredentialWorkUnavailable`.
  Use async helpers on runtime threads; cancellation does not release a
  running blocking job's permit.
- Multi-tenant tenant boundary checks are mandatory on all user lookups and mutations.
- Refresh tokens must be hashed before persistence. `AuthRefreshRetryKey` and `REFRESH_RETRY_KEY_HEADER` define optional proof-bound direct-session recovery: the same current successor may be returned again during grace only after the host revalidates the exact operation, tenant, subject, session and history. Never log the key or credential.
- Expired or revoked tokens must fail verification closed.
- Direct access JWTs require a fresh non-nil `direct_nonce`, including refresh and proof-bound recovery, so same-second issuance never repeats a bearer. The nonce is not OAuth registration or revocation authority; direct `jti` remains absent. OAuth access JWTs must omit `direct_nonce` and be registered (`jti` -> `oauth_tokens.token_kind = access`); the host extractor must reject missing/revoked/mismatched access rows, and family revocation must fence access and refresh rows together. Nonce-less direct access tokens require refresh or reissuance; refresh credentials and sessions are unchanged. Do not mix old and new issuers/readers during rollout.

### Events / Outbox Side Effects

- State changes (user registration, password changes, token revocation) emit domain events for audit and session termination.

### Errors / Failure Codes

- `AuthError` and port-specific mutation errors (`AuthAdminMutationError`, `AuthLifecycleMutationError`) represent typed failure reasons (InvalidCredentials, TokenExpired, UserNotFound, ValidationFailed). `AuthLifecycleMutationError::InvalidVerificationToken` keeps verification-token rejection distinct from ordinary input validation. Invalid/expired reset, verification, invitation, email-change and refresh credentials map to GraphQL `UNAUTHENTICATED`, matching REST; duplicate email and policy validation map to `BAD_USER_INPUT`. `AuthLifecycleMutationError::TenantUnavailable` represents both missing and inactive tenant admission, mapped to generic not-found semantics, not an account or credential error.

## Current worker service contexts

`WorkerServiceContextPort` / `WorkerServiceContextRuntime` resolve one bounded, exact-tenant
read context for a real selected consumer. The port belongs to Auth, not Index or Inventory.
Its request carries tenant, consumer, correlation and a read budget, never an event actor,
saved claim set, invented service identity or authorization receipt. Returned contexts must
retain exact scope, a non-nil UUID service actor, bounded deadline and read semantics.

The server adapter resolves a deployment-owned `SecretRef` using `rustok-secrets` and calls
the same current access-token/principal resolver as authenticated transports. Only OAuth
`client_credentials` service principals are admitted; current app grants and module availability
restrict claims. The adapter uses that admitted permission snapshot directly, without a second
asynchronous policy lookup. The returned read deadline is the lesser of the remaining task
budget and the effective credential expiry, with expired credentials or sub-millisecond
remaining deadlines rejected. This admission bound does not cancel already-started reads.
The host projects current authenticated facts into canonical `AuthContext` and
uses `AuthContext::port_actor()`: service actors carry the genuine authenticated `client_id`,
which is distinct from the separately verified application/JWT subject. That distinction is not
an identity defect and the worker must not introduce a competing subject-based actor rule.
Secret resolution uses `resolve_fresh_for_tenant`, which enforces the canonical tenant policy
without consulting or populating the shared secret cache; invalidate-then-resolve is not an
atomic freshness guarantee. No permission is added by this port. Credential material and full contexts
are not persisted in jobs, events or runtime-extension metadata and are never logged.
Absent configuration is unavailable, not a system/admin fallback. This source contract has no
new HTTP/GraphQL authentication protocol and does not auto-create a service principal.

The actual selected consumer uses this port as `inventory-stock-primary`. Host bindings are
`RUSTOK_WORKER_SERVICE_TOKENS_JSON` (at most 256 bindings / 256 KiB), containing exact canonical
SecretRef DTOs only, never nested inline tokens. The optional mounted resolver uses
`RUSTOK_WORKER_SERVICE_SECRET_MOUNT_ROOT`. Each read budget is 1 ms–30 seconds; token material is
at most 16 KiB. Configuration validation and context tests are uncompiled/unrun; actual OAuth,
module-availability, secret rotation/revocation and deployment evidence remain pending.

### Recovery email dispatch (source only)

`claim_recovery_email_attempt` returns an exclusive in-process attempt capability
only after the owner transaction commits. Duplicate wakeups report missing,
waiting, in-flight or closed state. The capability has immutable tenant, user,
intent, revision, locale, purpose, deadline and ordinal; it is not Clone or a
transport DTO. `settle_recovery_email_attempt` consumes it and checks the exact
retained fence. Unknown results quarantine; only proven temporary refusals
schedule a bounded retry. A consumer still must check live account and signing
authority just before SMTP, and must classify Email outcomes conservatively.

The candidate `RecoveryEmailListener` implements the existing acknowledged
`EventHandler` contract. `AuthModule` registers it only when a host explicitly
supplies `RecoveryEmailListenerBinding`. The `RecoveryEmailDelivery` adapter
is trusted in-process, not a public port DTO. `RecoveryEmailAttempt::is_current`
corroborates time and observes the retained tenant/user/ordinal fence. No
transaction spans SMTP. Missing or waiting work refuses acknowledgement;
settled unknown outcomes acknowledge only after quarantine commits.

`RecoveryEmailListener::recover_one` is the bounded owner recovery entrypoint.
Its `RecoveryEmailRecoveryCursor` is only an in-memory keyset scan position.
The listener ACKs confirmed pending retry/in-flight observations and settled
results; it must be installed together with the supervised owner recovery
pass. Recovery does not depend on Outbox/Iggy failure counters or journal
retention. Missing/unconfirmed state remains a delivery failure.

### Offline recovery email reconciliation

`reconcile_recovery_email_attempt` accepts one exact tenant/intent/ordinal,
operator and external evidence UUIDs, and a typed SMTP decision. It terminalizes
only quarantined work. No-acceptance closure requires expiry and an operator
attestation that the prior sender is quiesced and evidence proves no SMTP
acceptance. This is not a resend capability. Exact repeats return the retained
receipt; different evidence or stale scope is refused. The original quarantine
time and attempt are retained, and database guards make the evidence immutable.
The caller is a trusted deployment operator adapter; UUIDs are attribution,
not authentication. No raw provider transcript, recipient or token is accepted.

### Recovery email retention and physical deletion

The existing full Auth retention sweep cancels expired undispatched intents
and removes only terminal intent rows strictly more than 30 days beyond the
latest of original expiry, settlement and reconciliation. Session-only cleanup
remains unchanged. Unresolved/admitted attempts are never deleted by retention.
User and tenant hard-delete admission refuses retained intents, with PostgreSQL
NOWAIT parent probes and SQLite guards in addition to the existing FK RESTRICT.
The administrative user deletion API is deactivation; physical removal is
staged after owner retention, not an evidence-erasing cascade. The database
also refuses premature terminal deletion using a conservative database-time
lower bound; the owner sweep independently verifies time.

### Bounded credential admission

Auth issues and accepts complete JWT wire values of at most 16 KiB for every
purpose; malformed compact segments are refused before verification. Issuer
and audience are canonical, bounded deployment values. OAuth scope admission
uses the shared `rustok-api::context` policy (256 entries, 512 bytes per token,
8 KiB combined including delimiters). Persisted oversized or malformed scope
policies fail closed, never truncate; reconfigure such an app before issuing
new credentials. Empty service scopes still confer no authority. GraphQL
session listing and credential-producing administrative mutations consume
the shared Auth ingress budget, including aliases.

### Account-bound recovery and opaque credentials

The owner exposes `RecoveryIdentity`, `issue_bound_password_reset_token`,
`decode_bound_password_reset_token`, and the corresponding bound email
verification functions. The server maps persisted accounts to this DTO and
keeps the existing transaction/revision checks. The signed subject format
is unchanged, but structured claims are never lowercased: UUID, revision,
canonical mailbox and MAC spelling must match exactly. Reset and verification
lifetimes cannot exceed 15 minutes and 24 hours respectively. A stale
credential MAC is checked with constant-time purpose-specific verification.
The legacy generic email encoders are not account recovery authorization.

The owner supplies the shared dummy password hash and timing mask. New opaque
credentials are canonical nonzero 256-bit hex values; direct refresh/logout
admit bounded legacy opaque values (at most 1024 bytes) before digest lookup.
A malformed token cannot confirm an explicitly expected logout lineage.

### OAuth credential proofs

The Auth owner exposes `is_valid_s256_challenge`, `verify_pkce_s256`,
`generate_oauth_authorization_code` and bounded presented-code/revocation
hash helpers. S256 challenges must be canonical unpadded base64url SHA-256
digests; verifiers must be 43–128 unreserved ASCII bytes. Authorization codes
keep their existing base64url wire format and exact-value lookup semantics.
OAuth refresh uses the bounded opaque refresh helper; revocation accepts both
opaque and JWT credentials up to the Auth JWT cap without decoding. The host
rechecks registered callback safety against current app type and manifest
policy at authorize, code issuance, and both exchange admission and commit.
