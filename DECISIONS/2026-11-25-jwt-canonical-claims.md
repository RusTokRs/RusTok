# Canonical JWT claims

- Date: 2026-11-25
- Decision status: Accepted
- Implementation status: In progress
- Owners: Auth; server host composition
- Extends: [Mandatory JWT key identity](2026-11-25-jwt-mandatory-key-identity.md).
- Supersedes: None
- Superseded by: None

## Context

AGENTS.md §13 rejects pre-release compatibility paths for repository-owned
tokens. Previously, missing access grant type defaulted to a direct
principal, missing scopes defaulted to an empty vector, and invites without
an issuance nonce could still decode. Current issuers already produce these
fields.

## Decision

The access claim model requires explicit grant_type and scopes. The
existing principal validation remains authoritative: direct sessions have
no OAuth client or OAuth access row ID and have empty scopes; OAuth access
must bind the client and durable access-token registration. Missing or null
grant type or scopes must fail decoding, not select a default principal.
The nullable OAuth identifiers represent actual domain optionality, not
a historical format.

Direct access issuance also requires a private `direct_nonce`: a fresh,
non-nil UUID on every signing, including refresh and proof-bound recovery.
It distinguishes bearers issued for the same session in one JWT NumericDate
second without assigning a durable OAuth registration to a direct session.
Direct tokens still omit `jti`; OAuth tokens keep their durable `jti` and
must not carry `direct_nonce`. A missing, null or nil direct nonce fails
verification; an explicitly supplied OAuth nonce is rejected. The nonce is
not a revocation or replay authority: the session row and refresh history
retain those responsibilities.

Invite claims require a unique non-nil UUID jti. Reject missing, null
and nil nonces. A missing custom role slug still denotes a baseline role.
The exact persisted token digest remains the single-use authority; the
nonce is not a replacement for transactional invite consumption.

## Cutover and verification

Reissue obsolete development JWTs and invitation links; do not introduce
old/new claim types, format readers or fallback. No database schema or
destructive operation is introduced. Do not delete non-disposable invite
or session state. The earlier grant-type/scopes and invitation cutover did
not affect already canonical tokens. Direct access tokens predating the
2026-12-14 nonce clarification require refresh or reissuance; their refresh
credentials and persisted sessions remain valid. Source regressions sign
malformed payloads with valid keys and issue two direct tokens with identical
NumericDate claims but distinct nonces. Scoped Rust compilation and regression
execution remain unverified.

## Sources of truth and ownership

Auth owns the closed claim types and verifies them after exact purpose-key selection. The
session and OAuth stores retain authority for live credential state.

## Invariants

Direct and OAuth access claims have distinct explicit shapes. Direct bearer
issuance is distinct even when its signed times are identical. An invitation
binds its exact scope and issuer evidence.

## Non-goals

The claim model does not migrate unrelated session schemas or replace request-time revocation
and policy checks.

## Data, transaction, and concurrency boundary

Claim decoding is local. Current session, token and invitation records remain governed by their
owner write transactions.

## Context dimensions

Check the exact tenant, principal, session or OAuth identity, grant type and scope relevant to
the credential purpose.

## Events and projections

Decoded claims carry evidence to request admission and are not authoritative projections of
current RBAC or OAuth grants.

## Failure semantics

Reject absent, unknown or mismatched claim fields before authorizing the credential. Reissue
obsolete pre-release credentials.

## Migration and cutover

Deploy issuers and readers together. Existing tokens with removed shapes require
reauthentication or reissuance. Direct access tokens without `direct_nonce`
are rejected immediately by updated readers, including tokens issued before
this change; do not mix old and new replicas: an old issuer can still sign
nonce-less bearers during a rolling deployment. Drain old issuers before
admitting new readers (or replace all replicas together). Refresh credentials
and persisted session state are unchanged; a client can exchange a valid
refresh credential for a new bearer, or sign in again if none remains.
OAuth registration IDs and tokens are unchanged.

## Alternatives considered

Filling missing principal and scope fields with defaults would treat a different input shape as
an authorized canonical credential. Reusing OAuth `jti` for direct access would
incorrectly imply durable OAuth registration; relying only on `iat` would
repeat a bearer in the same second.

## Verification

Exercise emitted claim round trips and rejection of prior missing/defaulted fields with
otherwise valid signatures. Fix the signing clock in a regression to prove
that identical `iat`/`exp` still produce different direct bearers and nonces;
retain OAuth registration identity and reject a direct nonce on OAuth.

## Consequences

Credential producers must supply the explicit principal and scope state required by the current
format.
